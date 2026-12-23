//! `repair check`: an item judged again after an agent edited the app. The app is generated
//! afresh from the same assembly input to tell the edits apart from the tool's output; the edits
//! may not touch what the brief says not to edit. The gates that can run without a deployment
//! judge the app again (G6, G2, and G4a, G4b and G4c on fixtures, on the pages an edit reaches),
//! and a worksheet's query is run on the model and compared with Tableau's rows (G1, one
//! worksheet at a time). The item's subjects are judged by what those gates find, and anything
//! they find that the run did not is a regression.
//!
//! The run's reports are the "before": the check is only sound with the tool that made the run,
//! so a run made by another build of the tool (its program's SHA-256, which the run records), or
//! whose app the tool would generate otherwise today, is not judged.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use rfm_fabric::dax::{DaxQuery, DaxResult};
use rfm_ir::app::{AppInput, QueryFieldType, QueryModule, ZoneRender};
use rfm_ir::gates::{
    DataMode, FailedCheck, G1Report, G2Report, G4aOutline, G4aReport, G4bReport, G4cReport,
    G6StepKind, GateId, GateOutcome, LibraryLayer, SheetLayer,
};
use rfm_ir::oracle::{Column, OracleCapture};
use rfm_ir::plan::{DataPlan, ResultColumn, ResultSource, ScalarType};
use rfm_pipeline::candidate;
use rfm_plan::dax::result_name;
use rfm_validate::gates::toolchain::NodeToolchain;
use rfm_validate::gates::{g1, g2, g4, g6};
use serde::Serialize;

use super::brief::QUERIES;
use super::findings::{self, Finding, ItemClass};
use super::inputs::{Inputs, Source, SourceMap, locate};
use super::{Item, Subject};
use crate::score::{self, Results, variant};
use crate::{Error, fleet, packages, util};

/// The version of [`RepairCheck`]'s shape: raised when a field changes meaning.
pub const CHECK_VERSION: u32 = 1;

/// Runs a DAX query on the semantic model the app queries: the rows, or why there are none.
pub type ModelQuery<'a> = &'a dyn Fn(&DaxQuery) -> Result<DaxResult, ModelFailure>;

/// Why a query gave no rows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelFailure {
    /// The model could not be reached (no sign-in, no such model): G1 is not evaluable.
    Unavailable(String),
    /// The model refused or failed the query: G1 fails.
    Failed(String),
}

/// What `repair check` judges, and with what.
pub struct CheckOptions<'a> {
    /// The run's output directory or the assembled app, as for [`super::list`].
    pub dir: &'a Path,
    /// The item's id.
    pub item: &'a str,
    /// The TypeScript packages (`kit` and `assembler`, built).
    pub packages: &'a Path,
    /// The oracle capture the run read.
    pub capture: Option<&'a Path>,
    /// Tableau's rendered view the run read, when it is not beside the capture.
    pub evidence: Option<&'a Path>,
    /// The semantic model, for G1; without it a query is not evaluable.
    pub model: Option<ModelQuery<'a>>,
}

/// The outcome of a check, of the item or of one subject.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum CheckOutcome {
    /// It passes, and nothing that passed before fails.
    Pass,
    /// It still fails, an edit is not allowed, or something that passed before fails.
    Fail,
    /// It could not be judged; never a pass. The reason says what is missing.
    NotEvaluable,
}

/// `repair check`: an item judged again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RepairCheck {
    /// [`CHECK_VERSION`].
    pub version: u32,
    /// The app's package name.
    pub app: String,
    /// The item's id.
    pub item: String,
    /// The item's key.
    pub key: String,
    /// The SHA-256 of the program that made the check: for a run's item, the one the run
    /// recorded as its own.
    pub evaluator: String,
    /// Pass only when the item passes and nothing that passed before fails.
    pub outcome: CheckOutcome,
    /// One line: the outcome, the subjects that pass, by chart shape, and the regressions.
    pub summary: String,
    /// Why it could not be judged, when it could not.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// The item alone: whether every subject passes.
    pub item_outcome: CheckOutcome,
    /// The files edited, relative to the app.
    pub edits: Edits,
    /// Edits the brief does not allow.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub forbidden: Vec<Forbidden>,
    /// The pages the edits reach, which the fixture gates render again.
    pub reached: Reached,
    /// The gates, run again or not.
    pub gates: Vec<GateRun>,
    /// The worksheets whose query was run on the model again.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub g1: Vec<G1Run>,
    /// The item's subjects, by chart shape, then name.
    pub subjects: Vec<SubjectOutcome>,
    /// The subjects' outcomes by chart shape.
    pub shapes: Vec<ShapeTally>,
    /// Checks the run failed that pass now, within what was judged again.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub now_pass: Vec<CheckRef>,
    /// Checks that fail now and did not before.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub regressions: Vec<CheckRef>,
    /// What else to know about how it was judged.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
    /// This report, relative to the run's directory.
    pub report: String,
}

/// The files edited.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Edits {
    /// Files the tool did not write.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub added: Vec<String>,
    /// Files whose bytes differ from the tool's.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub changed: Vec<String>,
    /// Files the tool wrote that are gone.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub removed: Vec<String>,
}

impl Edits {
    fn all(&self) -> impl Iterator<Item = &String> {
        self.added.iter().chain(&self.changed).chain(&self.removed)
    }

    fn is_empty(&self) -> bool {
        self.all().next().is_none()
    }
}

/// An edit the brief does not allow.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Forbidden {
    /// The file, relative to the app (the kit's as `../../packages/kit/…`).
    pub path: String,
    /// Why it may not be edited.
    pub reason: String,
}

/// The pages the edits reach.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Reached {
    /// Every page, because an edited file is shared or not in the source map.
    pub everything: bool,
    /// The pages, by name.
    pub dashboards: Vec<String>,
    /// Why every page is reached.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub reasons: Vec<String>,
}

/// A gate, run again or not.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GateRun {
    /// As the scorecard names it.
    pub gate: String,
    /// The data mode.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mode: Option<DataMode>,
    /// Whether it ran.
    pub ran: bool,
    /// Its outcome, when it ran.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub outcome: Option<GateOutcome>,
    /// Why it did not run, or what it could not evaluate.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Its report, relative to the run's directory.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub report: Option<String>,
}

/// A worksheet's query, run on the model again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct G1Run {
    /// The worksheet.
    pub worksheet: String,
    /// Its query module.
    pub query: String,
    /// G1's outcome in the run, when it judged the worksheet.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub before: Option<GateOutcome>,
    /// G1's outcome now.
    pub outcome: GateOutcome,
    /// Why it fails or could not be evaluated.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// G1's report, relative to the run's directory.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub report: Option<String>,
}

/// One subject of the item, judged again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SubjectOutcome {
    /// As the item names it.
    pub subject: String,
    /// The worksheet it draws or is.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub worksheet: Option<String>,
    /// The worksheet's chart shape.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shape: Option<String>,
    /// Its outcome.
    pub outcome: CheckOutcome,
    /// Why it fails or could not be judged.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// The subjects of one chart shape.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ShapeTally {
    /// The chart shape; absent for subjects that draw no worksheet.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shape: Option<String>,
    /// Subjects that pass.
    pub pass: usize,
    /// Subjects that fail.
    pub fail: usize,
    /// Subjects not judged.
    pub not_evaluable: usize,
}

/// A check of a gate, as [`super::list`] groups it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckRef {
    /// The gate.
    pub gate: String,
    /// The check.
    pub check: String,
    /// The data mode.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mode: Option<DataMode>,
    /// The subject.
    pub subject: String,
    /// The key of the item it belongs to.
    pub key: String,
}

/// What a file of a source map that is no page's own reaches: every page.
const SHARED: &[&str] = &["template", "library", "derived"];

/// Why a gate that the check does not run is not judged again.
const NOT_RERUN: &str = "not run again by `repair check`; `rayfin-migrate run` judges it again";

/// Why a filter control's domain is not judged again: its query runs on the model, inside a run.
const DOMAINS_NOT_RERUN: &str = "not run again by `repair check`: the domain gate runs the \
    control's query on the model, inside `rayfin-migrate run`. A run that exits 5 (passed, not \
    fully evaluated) has not finished judging either, which is not a failed repair";

/// Judges the item `options.item` of the run or assembled app at `options.dir` again, writes the
/// result to `repair/<item>/check.json` under the run's directory (with the gates' reports and
/// the app as the tool generated it beside it) and returns it.
///
/// # Errors
///
/// As [`locate`]; [`Error::Usage`] when there is no such item, no app, the oracle capture or
/// rendered view the run read is not given or is another, or the packages are not built;
/// [`Error::Step`] when the app cannot be generated afresh or a report cannot be written.
pub fn check(
    options: &CheckOptions<'_>,
    progress: &mut dyn FnMut(&str),
) -> Result<RepairCheck, Error> {
    let inputs = locate(options.dir)?;
    let items = super::items(&inputs);
    let Some(item) = items.iter().find(|i| i.id == options.item) else {
        return Err(Error::Usage(format!(
            "{} has no item {}: run `rayfin-migrate repair list {}`",
            options.dir.display(),
            options.item,
            options.dir.display()
        )));
    };
    let (Some(app), Some(input)) = (inputs.app_dir.clone(), inputs.input.clone()) else {
        return Err(Error::Usage(format!(
            "{} has no generated app to check",
            options.dir.display()
        )));
    };
    let input_path = inputs.dir.join("app-input.json");
    let capture = given_capture(options.capture, &inputs)?;
    let view = given_view(options, &inputs)?;
    let toolchain = NodeToolchain::find().map_err(|e| Error::Usage(e.to_string()))?;
    let built = packages::verify(options.packages)?;
    let out = inputs.dir.join("repair").join(&item.id);
    util::remove_dir(&out)?;
    let evaluator = crate::evaluator()?;
    let mut c = Checked::new(&inputs, item, &out, &evaluator);
    if inputs.source == Source::Run {
        if let Some(why) = other_evaluator(&inputs, &evaluator) {
            return c.finish_not_evaluable(&why);
        }
        let key = crate::generate_key(&util::read(&input_path)?, options.packages, &built)?;
        match std::fs::read_to_string(inputs.dir.join("state/generate.key")) {
            Ok(old) if old.trim() == key => {}
            Ok(_) => {
                return c.finish_not_evaluable(
                    "the tool would generate the app otherwise today (its assembler, its kit or \
                     the assembly input changed since the run): the run's reports cannot be the \
                     \"before\". Check with the build of the tool that made the run, or run \
                     `rayfin-migrate run` again and repair its output",
                );
            }
            Err(_) => c.notes.push(
                "the run recorded no key for the app it generated: the tool is taken to be the \
                 one that made the run"
                    .into(),
            ),
        }
    } else {
        c.notes.push(
            "an assembled app records nothing of the tool that made it: if the tool changed \
             since, what it now generates otherwise counts as edits, and its gates may judge \
             otherwise than they did"
                .into(),
        );
    }

    progress("repair check: generating the app afresh, to tell the edits apart");
    let baseline = out.join("baseline").join(&inputs.package);
    let mut assemble = toolchain.script(&options.packages.join("assembler/dist/cli.js"));
    assemble.arg(&input_path).arg("--out").arg(&baseline);
    util::run(&mut assemble, "the assembler")?;
    c.result.edits = edits(&baseline, &app)?;
    c.result.forbidden = forbidden(&c.result.edits);
    let kit = app.join("../../packages/kit");
    if kit.is_dir() {
        for path in kit_edits(options.packages, &kit)? {
            c.result.forbidden.push(Forbidden {
                path: format!("../../packages/kit/{path}"),
                reason: "the component library: when it cannot draw what Tableau draws, report a \
                         library gap instead of working round it"
                    .into(),
            });
        }
    }
    if !c.result.forbidden.is_empty() {
        let why = format!(
            "{} edit(s) to files the brief says not to edit: undo them, then check again",
            c.result.forbidden.len()
        );
        return c.finish_fail(&why);
    }
    if c.result.edits.is_empty() {
        return c.finish_fail("no edits: the app is as the tool generated it");
    }
    c.result.reached = reach(&input, &inputs.map, &c.result.edits);

    progress("repair check: G6 (typecheck, lint, format, test, build, fixture build)");
    let assembler = options.packages.join("assembler/dist/cli.js");
    let prefix = &input.app.env_prefix;
    let g6run = g6::run(&g6::G6Options {
        app: app.clone(),
        toolchain: toolchain.clone(),
        assembler: assembler.clone(),
        env: vec![
            (
                format!("{prefix}_MODEL_WORKSPACE_ID"),
                crate::NIL.to_owned(),
            ),
            (format!("{prefix}_MODEL_ID"), crate::NIL.to_owned()),
        ],
    });
    let fixture_built = g6run
        .report
        .steps
        .iter()
        .any(|s| s.step == G6StepKind::FixtureBuild && s.exit_code == Some(0));
    let g6 = g6run.report;
    c.ran("g6", None, g6.outcome, None, &c.write("g6.json", &g6)?);

    let mut g2_report: Option<G2Report> = None;
    match options.capture.filter(|_| capture.is_some()) {
        Some(path) => {
            progress("repair check: G2 (formats)");
            let report = g2::run(&g2::G2Options {
                toolchain: toolchain.clone(),
                assembler,
                input: input_path.clone(),
                app: app.clone(),
                capture: path.to_path_buf(),
                // The view the run compared with, as for the rendered gates.
                evidence: match (inputs.source, &inputs.evidence_sha256) {
                    (Source::Run, None) => None,
                    _ => options
                        .evidence
                        .map(Path::to_path_buf)
                        .or_else(|| options.capture.and_then(g4::TableauView::beside)),
                },
            });
            c.ran(
                "g2",
                None,
                report.outcome,
                None,
                &c.write("g2.json", &report)?,
            );
            g2_report = Some(report);
        }
        None => c.not_run("g2", None, "no oracle capture"),
    }

    let mut scoped = input.clone();
    if !c.result.reached.everything {
        scoped
            .dashboards
            .retain(|d| c.result.reached.dashboards.contains(&d.name));
    }
    let mut fixture: Option<(G4aReport, G4bReport, G4cReport)> = None;
    let why_not = if !fixture_built {
        Some("the fixture build failed (G6)")
    } else if scoped.dashboards.is_empty() {
        Some("no edit reaches a page")
    } else {
        None
    };
    if let Some(why) = why_not {
        for gate in ["g4a", "g4b", "g4c"] {
            c.not_run(gate, Some(DataMode::Fixture), why);
        }
    } else {
        progress(&format!(
            "repair check: G4b, G4a and G4c on fixtures, {} page(s)",
            scoped.dashboards.len()
        ));
        let render = g4::render(&g4::RenderOptions {
            input: &scoped,
            app: app.clone(),
            built: true,
            evidence: true,
            screenshot: true,
        });
        // Judged against the whole input, so that a button to a page the check did not open still
        // finds it, then cut to the pages it opened.
        let mut b = g4::g4b(&input, capture.as_ref(), &view, &render);
        let outline_model: Option<rfm_ir::semantic::SemanticModel> =
            match util::read_json(&inputs.dir.join(super::OUTLINE_MODEL)) {
                Ok(model) => Some(model),
                Err(Error::Io { source, .. }) if source.kind() == std::io::ErrorKind::NotFound => {
                    None
                }
                Err(_) => {
                    c.notes
                        .push("the kept outline model could not be read".into());
                    None
                }
            };
        let mut a = g4::g4a_with_geography(
            &input,
            capture.as_ref(),
            &render,
            &BTreeMap::new(),
            &BTreeMap::new(),
            outline_model
                .as_ref()
                .map(|model| (model, options.packages)),
        );
        if !c.result.reached.everything {
            reached_part(&mut b, &mut a, &scoped, &render);
        }
        let g4c = g4::g4c(&input, &render, &view);
        g4::write_screenshots(&render, &out)
            .map_err(|e| Error::Step(format!("cannot write the screenshots: {e}")))?;
        g4::write_comparisons(&input, &render, &view, &out)
            .map_err(|e| Error::Step(format!("cannot write the reviewer's pictures: {e}")))?;
        let fixture_mode = Some(DataMode::Fixture);
        c.ran(
            "g4a",
            fixture_mode,
            a.outcome,
            None,
            &c.write("reports/g4a.fixture.json", &a)?,
        );
        c.ran(
            "g4b",
            fixture_mode,
            b.outcome,
            None,
            &c.write("reports/g4b.fixture.json", &b)?,
        );
        c.ran(
            "g4c",
            fixture_mode,
            g4c.outcome,
            None,
            &c.write("reports/g4c.fixture.json", &g4c)?,
        );
        fixture = Some((a, b, g4c));
    }

    let judged = rejudged(item, &input, &c.result.edits);
    if !judged.is_empty() {
        progress(&format!(
            "repair check: G1, {} worksheet(s) on the model",
            judged.len()
        ));
    }
    let plan: Option<(String, DataPlan)> = match &inputs.plan {
        Some(path) => Some((scenario_of(path), util::read_json(path)?)),
        None => None,
    };
    for worksheet in &judged {
        let (mut run, report) = g1_one(&G1Context {
            inputs: &inputs,
            input: &input,
            app: &app,
            baseline: &baseline,
            capture: capture.as_ref(),
            view: &view,
            plan: plan.as_ref(),
            model: options.model,
            worksheet,
        });
        if let Some(report) = report {
            run.report = c.write(&format!("g1/{}.json", run.query), &report)?;
        }
        c.result.g1.push(run);
    }
    if !c.result.g1.is_empty() {
        let has = |o: GateOutcome| c.result.g1.iter().any(|r| r.outcome == o);
        let outcome = if has(GateOutcome::Fail) {
            GateOutcome::Fail
        } else if has(GateOutcome::NotEvaluable) {
            GateOutcome::NotEvaluable
        } else {
            GateOutcome::Pass
        };
        c.ran("g1", None, outcome, None, &None);
    }

    let scope = Scope {
        g2: g2_report.is_some(),
        fixture: fixture.is_some(),
        marks: fixture.as_ref().map_or_else(BTreeMap::new, |(a, _, _)| {
            a.worksheets
                .iter()
                .map(|w| (w.worksheet.clone(), w.painted_outlines.clone()))
                .collect()
        }),
        dashboards: scoped.dashboards.iter().map(|d| d.name.clone()).collect(),
        worksheets: shown(&scoped),
        g1: c.result.g1.iter().map(|r| r.worksheet.clone()).collect(),
    };
    let after = after_inputs(
        &inputs,
        &input,
        &scope,
        g6,
        g2_report,
        fixture,
        &c.result.g1,
    );
    c.judge(&inputs, &after, &scope);
    c.not_rerun(&inputs, &scope);
    c.finish()
}

/// The capture the run read, given again: checked by its SHA-256 when the run names one.
///
/// # Errors
///
/// [`Error::Usage`] when it is another, or the run read none.
pub(crate) fn same_capture(path: &Path, inputs: &Inputs) -> Result<(), Error> {
    match (&inputs.capture_sha256, inputs.source) {
        (Some(sha), _) => {
            let found = util::sha256(&util::read(path)?);
            if &found == sha {
                Ok(())
            } else {
                Err(Error::Usage(format!(
                    "{} is not the oracle capture the run read (its SHA-256 differs): give the \
                     same file",
                    path.display()
                )))
            }
        }
        (None, Source::Run) => Err(Error::Usage(format!(
            "the run read no oracle capture, so {} cannot be the one it compared with: leave \
             --capture out",
            path.display()
        ))),
        (None, Source::App) => Ok(()),
    }
}

/// Checks that `path` is Tableau's rendered view the run read, by its SHA-256.
///
/// # Errors
///
/// [`Error::Usage`] when it is another, or the run read none.
pub(crate) fn same_evidence(path: &Path, inputs: &Inputs) -> Result<(), Error> {
    match (&inputs.evidence_sha256, inputs.source) {
        (Some(sha), _) => {
            if &util::sha256(&util::read(path)?) == sha {
                Ok(())
            } else {
                Err(Error::Usage(format!(
                    "{} is not Tableau's rendered view the run read (its SHA-256 differs): give \
                     the same file",
                    path.display()
                )))
            }
        }
        (None, Source::Run) => Err(Error::Usage(format!(
            "the run read no rendered view of Tableau, so {} cannot be the one it compared with: \
             leave --evidence out",
            path.display()
        ))),
        (None, Source::App) => Ok(()),
    }
}

/// Why this program cannot judge a run's item again, when it is not the program that made the run:
/// the run's reports are the "before", and another build's gates may judge otherwise. The key is
/// the program's SHA-256 ([`crate::evaluator`]), which the run records in
/// [`crate::EVALUATOR_KEY`] when it starts.
pub(crate) fn other_evaluator(inputs: &Inputs, evaluator: &str) -> Option<String> {
    let made = inputs.tool.as_deref().unwrap_or("an unknown build");
    let short = |sha: &str| sha.chars().take(12).collect::<String>();
    match std::fs::read_to_string(inputs.dir.join(crate::EVALUATOR_KEY)) {
        Ok(recorded) if recorded.trim() == evaluator => None,
        Ok(recorded) => Some(format!(
            "this program is not the one that made the run (the run was made by {made}, a \
             program whose SHA-256 begins {}; this one's begins {}): its gates may judge \
             otherwise, so the run's reports cannot be the \"before\". Check with the program \
             that made the run, or run `rayfin-migrate run` again with this one and repair its \
             output",
            short(recorded.trim()),
            short(evaluator)
        )),
        Err(_) => Some(format!(
            "the run records no key of the program that made it ({made}, a build that did not \
             record one), so this one cannot tell whether its gates judge alike: the run's \
             reports cannot be the \"before\". Run `rayfin-migrate run` again with this program \
             and repair its output"
        )),
    }
}

/// The arguments of `repair check` for `item` after the directory: the capture and the rendered
/// view the run read, by path when given, else as a placeholder for the agent's caller to fill;
/// and the options left as placeholders. The rendered view is left out when it is the one beside
/// the capture.
pub(crate) fn check_args(
    inputs: &Inputs,
    item: &Item,
    capture: Option<&Path>,
    evidence: Option<&Path>,
) -> (String, Vec<&'static str>) {
    let mut args = format!("--item {}", item.id);
    let mut unfilled = Vec::new();
    match capture {
        Some(path) => {
            args.push_str(&format!(" --capture {}", path.display()));
        }
        None if inputs.capture_sha256.is_some() => {
            args.push_str(" --capture <the capture the run read>");
            unfilled.push("--capture");
        }
        None => {}
    }
    if let Some(sha) = &inputs.evidence_sha256 {
        let beside = capture
            .and_then(g4::TableauView::beside)
            .and_then(|p| util::read(&p).ok())
            .is_some_and(|bytes| &util::sha256(&bytes) == sha);
        match evidence {
            _ if beside => {}
            Some(path) => args.push_str(&format!(" --evidence {}", path.display())),
            None => {
                args.push_str(" --evidence <Tableau's rendered view the run read>");
                unfilled.push("--evidence");
            }
        }
    }
    (args, unfilled)
}

fn given_capture(path: Option<&Path>, inputs: &Inputs) -> Result<Option<OracleCapture>, Error> {
    let needed = inputs.capture_sha256.is_some()
        || (inputs.source == Source::App && inputs.dir.join("reports/g2.json").is_file());
    let Some(path) = path else {
        return if needed {
            Err(Error::Usage(
                "the run compared the app with an oracle capture: give the same file with \
                 --capture"
                    .into(),
            ))
        } else {
            Ok(None)
        };
    };
    same_capture(path, inputs)?;
    util::read_json(path).map(Some)
}

fn given_view(options: &CheckOptions<'_>, inputs: &Inputs) -> Result<g4::TableauView, Error> {
    let path = options
        .evidence
        .map(Path::to_path_buf)
        .or_else(|| options.capture.and_then(g4::TableauView::beside));
    match (inputs.source, &inputs.evidence_sha256, path) {
        (Source::Run, None, Some(p)) if options.evidence.is_some() => Err(Error::Usage(format!(
            "the run read no rendered view of Tableau, so {} cannot be the one it compared with: \
             leave --evidence out",
            p.display()
        ))),
        (Source::Run, None, _) => Ok(g4::TableauView::absent()),
        (Source::Run, Some(_), None) => Err(Error::Usage(
            "the run compared the app with Tableau's rendered view: give the same file with \
             --evidence"
                .into(),
        )),
        (Source::Run, Some(_), Some(p)) => {
            same_evidence(&p, inputs)?;
            Ok(g4::TableauView::load(&p))
        }
        (Source::App, _, Some(p)) => Ok(g4::TableauView::load(&p)),
        (Source::App, _, None) => Ok(g4::TableauView::absent()),
    }
}

/// The files of the app (as committed, [`fleet::is_app_tree`]) that differ from the tool's.
fn edits(baseline: &Path, app: &Path) -> Result<Edits, Error> {
    let ours = util::files(baseline, &fleet::is_app_tree)?;
    let theirs = util::files(app, &fleet::is_app_tree)?;
    diff(baseline, &ours, app, &theirs)
}

fn diff(base: &Path, ours: &[String], edited: &Path, theirs: &[String]) -> Result<Edits, Error> {
    let ours_set: BTreeSet<&String> = ours.iter().collect();
    let theirs_set: BTreeSet<&String> = theirs.iter().collect();
    let mut edits = Edits {
        removed: ours_set
            .difference(&theirs_set)
            .map(|p| (*p).clone())
            .collect(),
        added: theirs_set
            .difference(&ours_set)
            .map(|p| (*p).clone())
            .collect(),
        ..Edits::default()
    };
    for path in ours_set.intersection(&theirs_set) {
        if util::read(&util::join(base, path))? != util::read(&util::join(edited, path))? {
            edits.changed.push((*path).clone());
        }
    }
    Ok(edits)
}

/// The files of the kit beside the app that differ from the tool's kit: its build, and the
/// sources it ships.
fn kit_edits(packages: &Path, kit: &Path) -> Result<Vec<String>, Error> {
    let mut out = Vec::new();
    let all = |_: &str, _: bool| true;
    for (part, keep) in [
        ("dist", &all as &dyn Fn(&str, bool) -> bool),
        ("src", &fleet::kit_source),
    ] {
        let tool = packages.join("kit").join(part);
        let copy = kit.join(part);
        let d = diff(
            &tool,
            &util::files(&tool, keep)?,
            &copy,
            &util::files(&copy, keep)?,
        )?;
        out.extend(d.all().map(|p| format!("{part}/{p}")));
    }
    out.sort();
    Ok(out)
}

/// The edits the brief does not allow (its "Do not edit").
fn forbidden(edits: &Edits) -> Vec<Forbidden> {
    edits
        .all()
        .filter_map(|path| {
            let name = path.rsplit('/').next().unwrap_or(path);
            let reason = if path.starts_with("migration/") {
                "the source map and the tool's records"
            } else if path.starts_with("packages/frontend/fixtures/") {
                "Tableau's rows, which the gates compare with"
            } else if matches!(
                name,
                "package.json"
                    | "package-lock.json"
                    | "npm-shrinkwrap.json"
                    | "pnpm-lock.yaml"
                    | "yarn.lock"
                    | ".npmrc"
            ) {
                "a manifest, lockfile or registry setting: the app's dependencies are the tool's"
            } else if name == "accepted-deviations.yaml" {
                "only a person writes it"
            } else {
                return None;
            };
            Some(Forbidden {
                path: path.clone(),
                reason: reason.to_owned(),
            })
        })
        .collect()
}

/// The pages the edits reach, by the nodes the source map says each edited file carries: a
/// page's own file reaches it, a zone's its page, a worksheet's every page that shows it (or a
/// legend of its scale). A file the map does not list, one shared by every page, or one that
/// carries no page, zone or worksheet reaches every page.
fn reach(input: &AppInput, map: &SourceMap, edits: &Edits) -> Reached {
    let mut reached = Reached::default();
    let mut dashboards: BTreeSet<&str> = BTreeSet::new();
    for path in edits.all() {
        let Some(file) = map.files.iter().find(|f| &f.path == path) else {
            reached
                .reasons
                .push(format!("`{path}` is not in the source map"));
            continue;
        };
        if SHARED.contains(&file.kind.as_str()) {
            reached
                .reasons
                .push(format!("`{path}` is shared by every page ({})", file.kind));
            continue;
        }
        let mut carries = false;
        for node in &file.nodes {
            for db in &input.dashboards {
                let shows = db.id.as_str() == node
                    || db.zones.iter().any(|z| {
                        z.zone.as_str() == node
                            || match &z.content {
                                ZoneRender::Sheet { sheet, .. } => sheet.as_str() == node,
                                ZoneRender::Legend { scale, .. } => input
                                    .scales
                                    .iter()
                                    .any(|s| &s.name == scale && s.sheet.as_str() == node),
                                _ => false,
                            }
                    });
                if shows {
                    dashboards.insert(db.name.as_str());
                }
            }
            carries |= ["db:", "zone:", "ws:"]
                .iter()
                .any(|prefix| node.starts_with(prefix));
        }
        if !carries {
            reached.reasons.push(format!(
                "`{path}` carries no page, zone or worksheet of the source map"
            ));
        }
    }
    reached.everything = !reached.reasons.is_empty();
    reached.dashboards = if reached.everything {
        input.dashboards.iter().map(|d| d.name.clone()).collect()
    } else {
        input
            .dashboards
            .iter()
            .filter(|d| dashboards.contains(d.name.as_str()))
            .map(|d| d.name.clone())
            .collect()
    };
    reached
}

/// G4b and G4a cut to the pages `scoped` holds, with their outcomes combined again over what is
/// left as the gates combine them: the gates judge every dashboard and worksheet of the input,
/// and those on pages the check did not open read as not rendered.
fn reached_part(b: &mut G4bReport, a: &mut G4aReport, scoped: &AppInput, render: &g4::Render) {
    let pages: BTreeSet<&str> = scoped.dashboards.iter().map(|d| d.name.as_str()).collect();
    b.dashboards
        .retain(|d| pages.contains(d.dashboard.as_str()));
    (b.outcome, b.not_evaluable) = g4::combine(
        b.dashboards
            .iter()
            .map(|d| (d.outcome, d.not_evaluable.as_ref())),
        "no page an edit reaches has a dashboard",
    );
    let worksheets = shown(scoped);
    a.worksheets.retain(|w| worksheets.contains(&w.worksheet));
    let layers: BTreeMap<&str, &SheetLayer> = render
        .sheets
        .iter()
        .map(|s| (s.sheet.as_str(), s))
        .collect();
    (a.outcome, a.not_evaluable) = g4::combine(
        a.worksheets
            .iter()
            .filter(|w| {
                layers
                    .get(w.worksheet.as_str())
                    .is_none_or(|s| s.layer != LibraryLayer::Composite || s.grammar)
            })
            .map(|w| (w.outcome, w.not_evaluable.as_ref())),
        "no page an edit reaches draws a worksheet with the chart grammar",
    );
}

/// The worksheets the pages of `input` draw.
fn shown(input: &AppInput) -> BTreeSet<String> {
    input
        .dashboards
        .iter()
        .flat_map(|d| &d.zones)
        .filter_map(|z| match &z.content {
            ZoneRender::Sheet { sheet, .. } => input.sheet(sheet).map(|s| s.name.clone()),
            _ => None,
        })
        .collect()
}

/// The worksheets whose query is run on the model again: a query or data item's, and any whose
/// query file was edited.
fn rejudged(item: &Item, input: &AppInput, edits: &Edits) -> Vec<String> {
    let mut out: BTreeSet<String> = BTreeSet::new();
    if matches!(item.class, ItemClass::Query | ItemClass::Data) {
        out.extend(item.subjects.iter().filter_map(|s| s.worksheet.clone()));
    }
    for path in edits.added.iter().chain(&edits.changed) {
        let Some(name) = path
            .strip_prefix(QUERIES)
            .and_then(|rest| rest.strip_suffix(".dax"))
        else {
            continue;
        };
        if let Some(sheet) = input.query(name).and_then(|q| input.sheet(&q.sheet)) {
            out.insert(sheet.name.clone());
        }
    }
    out.into_iter().collect()
}

/// The scenario of a data plan (`data/scenarios/<id>/plan.json`).
fn scenario_of(plan: &Path) -> String {
    plan.parent()
        .and_then(Path::file_name)
        .and_then(|n| n.to_str())
        .map_or_else(
            || rfm_pipeline::run::DEFAULT_SCENARIO.to_owned(),
            str::to_owned,
        )
}

struct G1Context<'a> {
    inputs: &'a Inputs,
    input: &'a AppInput,
    app: &'a Path,
    baseline: &'a Path,
    capture: Option<&'a OracleCapture>,
    view: &'a g4::TableauView,
    plan: Option<&'a (String, DataPlan)>,
    model: Option<ModelQuery<'a>>,
    worksheet: &'a str,
}

/// G1 on one worksheet: the query file as the app has it, run on the model, its rows compared
/// with Tableau's.
fn g1_one(cx: &G1Context<'_>) -> (G1Run, Option<G1Report>) {
    let before = cx
        .inputs
        .worksheets
        .iter()
        .find(|w| w.worksheet == cx.worksheet)
        .and_then(|w| w.g1);
    let mut run = G1Run {
        worksheet: cx.worksheet.to_owned(),
        query: String::new(),
        before,
        outcome: GateOutcome::NotEvaluable,
        reason: None,
        report: None,
    };
    let query = cx
        .input
        .sheets
        .iter()
        .find(|s| s.name == cx.worksheet)
        .and_then(|s| cx.input.query(&s.query));
    let Some(query) = query else {
        run.reason = Some("the app has no query module for the worksheet".into());
        return (run, None);
    };
    run.query.clone_from(&query.name);
    let file = format!("{QUERIES}{}.dax", query.name);
    let not_evaluable = |mut run: G1Run, reason: String| {
        run.reason = Some(reason);
        (run, None)
    };
    if query.module.is_some() {
        return not_evaluable(
            run,
            "the query reads the app's inputs (a query module): `rayfin-migrate run` judges it \
             in every state"
                .into(),
        );
    }
    let Ok(text) = std::fs::read_to_string(util::join(cx.app, &file)) else {
        return not_evaluable(run, format!("`{file}` is missing"));
    };
    let fresh = std::fs::read_to_string(util::join(cx.baseline, &file)).ok();
    if query.dax.is_none() && fresh.as_deref() == Some(text.as_str()) {
        run.outcome = GateOutcome::Fail;
        run.reason = Some(format!(
            "`{file}` is still the placeholder: write the query there"
        ));
        return (run, None);
    }
    let Some(capture) = cx.capture else {
        return not_evaluable(
            run,
            "needs the oracle capture the run read (--capture), to compare with Tableau's rows"
                .into(),
        );
    };
    let Some(model) = cx.model else {
        return not_evaluable(
            run,
            "needs a model: no semantic model holding the worksheet's columns was given".into(),
        );
    };
    let scenario = cx
        .plan
        .map_or(rfm_pipeline::run::DEFAULT_SCENARIO, |(s, _)| s.as_str());
    let planned = cx.plan.and_then(|(_, plan)| {
        plan.worksheets
            .iter()
            .find(|w| w.name == cx.worksheet)
            .and_then(|w| w.query.as_ref())
    });
    let oracle = g1::oracle_data(capture, scenario, cx.worksheet)
        .map(|d| d.table.columns)
        .unwrap_or_default();
    let columns = match planned {
        Some(plan) => plan.result.clone(),
        None => result_columns(query, &oracle),
    };
    let dax = columns.iter().fold(DaxQuery::new(text), |q, c| {
        q.expect(result_name(c), candidate::dax_type(c.value_type))
    });
    let result = match model(&dax) {
        Ok(result) => result,
        Err(ModelFailure::Unavailable(why)) => {
            return not_evaluable(run, format!("needs a model: {why}"));
        }
        Err(ModelFailure::Failed(error)) => {
            run.outcome = GateOutcome::Fail;
            run.reason = Some(format!("the query failed on the model: {error}"));
            return (run, None);
        }
    };
    let names: Vec<&str> = result.columns.iter().map(|c| c.name.as_str()).collect();
    let evidence = cx.view.evidence();
    let report = match planned {
        Some(plan) => {
            let mut plan = plan.clone();
            plan.result = columns;
            candidate::judge_geo(
                (capture, evidence),
                scenario,
                cx.worksheet,
                &plan,
                &names,
                &result.rows,
            )
            .map(|(report, _)| report)
        }
        None => candidate::candidate_of(&columns, &names, &result.rows).map(|mut candidate| {
            unshown(&mut candidate.mapping, &oracle);
            g1::evaluate_with_evidence(
                capture,
                evidence,
                scenario,
                cx.worksheet,
                Some(&candidate),
                &g1::G1Options::default(),
            )
        }),
    };
    match report {
        Ok(report) => {
            run.outcome = report.outcome;
            run.reason = match report.outcome {
                GateOutcome::Pass => None,
                GateOutcome::Fail => Some(format!(
                    "the rows differ from Tableau's ({}): read the report",
                    report
                        .classes
                        .iter()
                        .map(variant)
                        .collect::<Vec<_>>()
                        .join(", ")
                )),
                GateOutcome::NotEvaluable => {
                    report.not_evaluable.as_ref().map(|n| n.message.clone())
                }
            };
            (run, Some(report))
        }
        Err(error) => {
            run.outcome = GateOutcome::Fail;
            run.reason = Some(format!(
                "the result is not the query module's columns: {error}"
            ));
            (run, None)
        }
    }
}

/// Leaves out of a hand-written query's comparison each of Tableau's columns that no field of the
/// query module carries: the app does not show it (the worksheet reads it only to sort, filter or
/// rank), and the query is held to the columns the app reads. Which rows Tableau keeps by it is
/// still compared, through the columns the app shows.
fn unshown(mapping: &mut rfm_ir::gates::ColumnMapping, oracle: &[Column]) {
    for column in oracle {
        let Some(id) = &column.field_id else { continue };
        if mapping.columns.iter().any(|rule| &rule.oracle == id) {
            continue;
        }
        mapping.columns.push(rfm_ir::gates::ColumnRule::ignored(
            id.clone(),
            "no field of the app's query module carries it: the app does not show it, so a \
             query written by hand need not return it",
        ));
    }
}

/// The result columns of a query module that has no plan: each field's column, standing for its
/// column instance, mapped to Tableau's column of the same field id (else of the same field
/// whatever its kind suffix, when only one is), typed as Tableau types it.
fn result_columns(query: &QueryModule, oracle: &[Column]) -> Vec<ResultColumn> {
    let mut out: Vec<ResultColumn> = Vec::new();
    for field in &query.fields {
        let name = field
            .column
            .strip_prefix('[')
            .and_then(|n| n.strip_suffix(']'))
            .unwrap_or(&field.column)
            .to_owned();
        if out.iter().any(|c| c.name == name) {
            continue;
        }
        let tableau = oracle_column(oracle, &field.tableau_id);
        let value_type =
            tableau
                .and_then(|c| scalar(&c.data_type))
                .unwrap_or(match field.value_type {
                    QueryFieldType::String => ScalarType::String,
                    QueryFieldType::Number => ScalarType::Real,
                    QueryFieldType::Date => ScalarType::Date,
                });
        let source = if field.tableau_id.is_empty() {
            ResultSource::Grain
        } else {
            ResultSource::Measure { name: name.clone() }
        };
        out.push(ResultColumn {
            oracle_field: tableau
                .and_then(|c| c.field_id.clone())
                .unwrap_or_else(|| field.tableau_id.clone()),
            name,
            instance: field.instance.clone(),
            value_type,
            source,
        });
    }
    out
}

fn oracle_column<'a>(oracle: &'a [Column], id: &str) -> Option<&'a Column> {
    if id.is_empty() {
        return None;
    }
    if let Some(c) = oracle.iter().find(|c| c.field_id.as_deref() == Some(id)) {
        return Some(c);
    }
    let stem = unkinded(id);
    let mut same = oracle
        .iter()
        .filter(|c| c.field_id.as_deref().map(unkinded) == Some(stem));
    let one = same.next()?;
    same.next().is_none().then_some(one)
}

/// A field id without its kind suffix (`:nk]`, `:ok]`, `:qk]`).
fn unkinded(id: &str) -> &str {
    [":nk]", ":ok]", ":qk]"]
        .iter()
        .find_map(|s| id.strip_suffix(s))
        .unwrap_or(id)
}

fn scalar(data_type: &str) -> Option<ScalarType> {
    Some(match data_type {
        "string" => ScalarType::String,
        "int" => ScalarType::Integer,
        "float" => ScalarType::Real,
        "bool" => ScalarType::Boolean,
        "date" => ScalarType::Date,
        "date-time" | "datetime" => ScalarType::DateTime,
        _ => return None,
    })
}

/// What was judged again.
struct Scope {
    g2: bool,
    fixture: bool,
    marks: BTreeMap<String, Vec<G4aOutline>>,
    dashboards: BTreeSet<String>,
    worksheets: BTreeSet<String>,
    g1: BTreeSet<String>,
}

impl Scope {
    fn outline(&self, worksheet: &str, prior: &[G4aOutline]) -> (CheckOutcome, Option<String>) {
        let unavailable = |reason: &str| (CheckOutcome::NotEvaluable, Some(reason.to_owned()));
        let Some(outlines) = self.marks.get(worksheet) else {
            return unavailable("no painted outline comparison was made on this worksheet");
        };
        let checks = || outlines.iter().filter(|c| !c.not_checked);
        if let Some(check) = checks().find(|c| c.outcome == GateOutcome::Fail) {
            return (CheckOutcome::Fail, Some(check.details.join("; ")));
        }
        if let Some(check) = checks().find(|c| c.outcome == GateOutcome::NotEvaluable) {
            return unavailable(&check.details.join("; "));
        }
        let failed = || {
            prior
                .iter()
                .filter(|c| !c.not_checked && c.outcome == GateOutcome::Fail)
        };
        if failed().next().is_none() {
            return unavailable("the original painted outline comparison is unavailable");
        }
        for original in failed() {
            if let Some(dashboard) = &original.dashboard
                && !self.dashboards.contains(dashboard)
            {
                return unavailable(&format!(
                    "the failed outline on {dashboard} was not rechecked"
                ));
            }
            if !checks().any(|c| c.layer == original.layer && c.dashboard == original.dashboard) {
                return unavailable("the originally failing outline was not rechecked");
            }
        }
        (CheckOutcome::Pass, None)
    }

    fn covers(&self, f: &Finding) -> bool {
        if matches!(
            f.class,
            ItemClass::NotEvaluated | ItemClass::Unserved | ItemClass::Recapture
        ) {
            return false;
        }
        let fixture = self.fixture && f.mode == Some(DataMode::Fixture);
        match f.gate.as_str() {
            "g6" => true,
            "g2" => self.g2,
            "g1" => self.g1.contains(&f.subject),
            "g4a" => fixture && self.worksheets.contains(&f.subject),
            "g4b" | "g4c" => {
                fixture
                    && f.dashboard
                        .as_ref()
                        .is_some_and(|d| self.dashboards.contains(d))
            }
            _ => false,
        }
    }

    fn covers_check(&self, c: &FailedCheck) -> bool {
        let fixture = self.fixture && c.mode == Some(DataMode::Fixture);
        let on_page = || {
            self.dashboards
                .iter()
                .any(|d| c.subject == *d || c.subject.starts_with(&format!("{d}/")))
        };
        match c.gate {
            GateId::G6 => true,
            GateId::G2 => self.g2,
            GateId::G1 => self.g1.contains(&c.subject),
            GateId::G4a => fixture && self.worksheets.contains(&c.subject),
            GateId::G4b | GateId::G4c => fixture && on_page(),
            _ => false,
        }
    }
}

/// The run's inputs as they would read after the edits: the reports judged again in place of
/// theirs within the scope, an accepted deviation still accepted.
fn after_inputs(
    before: &Inputs,
    input: &AppInput,
    scope: &Scope,
    g6: rfm_ir::gates::G6Report,
    g2: Option<G2Report>,
    fixture: Option<(G4aReport, G4bReport, G4cReport)>,
    g1: &[G1Run],
) -> Inputs {
    let mut after = before.clone();
    let (fixture, g4c) = match fixture {
        Some((a, b, c)) => (Some((a, b)), Some(c)),
        None => (None, None),
    };
    if let Some((_, b)) = &fixture {
        let mut report = after
            .g4b
            .iter()
            .find(|(m, _)| *m == DataMode::Fixture)
            .map_or_else(|| b.clone(), |(_, r)| r.clone());
        report
            .dashboards
            .retain(|d| !scope.dashboards.contains(&d.dashboard));
        report.dashboards.extend(b.dashboards.iter().cloned());
        after.g4b.retain(|(m, _)| *m != DataMode::Fixture);
        after.g4b.push((DataMode::Fixture, report));
    }
    if let Some(c) = &g4c {
        let mut report = after
            .g4c
            .iter()
            .find(|(m, _)| *m == DataMode::Fixture)
            .map_or_else(|| c.clone(), |(_, r)| r.clone());
        report
            .dashboards
            .retain(|d| !scope.dashboards.contains(&d.dashboard));
        report.dashboards.extend(c.dashboards.iter().cloned());
        after.g4c.retain(|(m, _)| *m != DataMode::Fixture);
        after.g4c.push((DataMode::Fixture, report));
    }
    let results = Results {
        g2,
        g6: Some(g6),
        fixture,
        fixture_g4c: g4c,
        input: Some(input.clone()),
        ..Results::default()
    };
    let accepted: BTreeMap<(GateId, Option<DataMode>, &str, &str), _> = before
        .failed
        .iter()
        .filter_map(|c| {
            c.accepted
                .as_ref()
                .map(|a| ((c.gate, c.mode, c.subject.as_str(), c.check.as_str()), a))
        })
        .collect();
    let mut failed: Vec<FailedCheck> = before
        .failed
        .iter()
        .filter(|c| !scope.covers_check(c))
        .cloned()
        .collect();
    let fresh = score::failed_checks(&results).into_iter().chain(
        g1.iter()
            .filter(|r| r.outcome == GateOutcome::Fail)
            .map(|r| FailedCheck {
                gate: GateId::G1,
                mode: None,
                subject: r.worksheet.clone(),
                check: "values".into(),
                message: r.reason.clone().unwrap_or_default(),
                accepted: None,
            }),
    );
    for mut check in fresh.filter(|c| scope.covers_check(c)) {
        let id = (
            check.gate,
            check.mode,
            check.subject.as_str(),
            check.check.as_str(),
        );
        check.accepted = accepted.get(&id).map(|a| (*a).clone());
        failed.push(check);
    }
    after.failed = failed;
    after
}

/// A finding's identity across the two judgements.
type Identity = (String, Option<DataMode>, String);

fn identity(f: &Finding) -> Identity {
    (f.key.clone(), f.mode, f.subject.clone())
}

/// The result as it is built.
struct Checked<'a> {
    item: &'a Item,
    dir: PathBuf,
    out: PathBuf,
    result: RepairCheck,
    notes: Vec<String>,
}

impl<'a> Checked<'a> {
    fn new(inputs: &Inputs, item: &'a Item, out: &Path, evaluator: &str) -> Self {
        let report = util::relative(&inputs.dir, &out.join("check.json"));
        Self {
            item,
            dir: inputs.dir.clone(),
            out: out.to_path_buf(),
            notes: Vec::new(),
            result: RepairCheck {
                version: CHECK_VERSION,
                app: inputs.package.clone(),
                item: item.id.clone(),
                key: item.key.clone(),
                evaluator: evaluator.to_owned(),
                outcome: CheckOutcome::NotEvaluable,
                summary: String::new(),
                reason: None,
                item_outcome: CheckOutcome::NotEvaluable,
                edits: Edits::default(),
                forbidden: Vec::new(),
                reached: Reached::default(),
                gates: Vec::new(),
                g1: Vec::new(),
                subjects: Vec::new(),
                shapes: Vec::new(),
                now_pass: Vec::new(),
                regressions: Vec::new(),
                notes: Vec::new(),
                report,
            },
        }
    }

    fn relative(&self, path: &Path) -> String {
        util::relative(&self.dir, path)
    }

    fn write(&self, name: &str, value: &impl Serialize) -> Result<Option<String>, Error> {
        let path = self.out.join(name);
        util::write_json(&path, value)?;
        Ok(Some(self.relative(&path)))
    }

    fn ran(
        &mut self,
        gate: &str,
        mode: Option<DataMode>,
        outcome: GateOutcome,
        reason: Option<String>,
        report: &Option<String>,
    ) {
        self.result.gates.push(GateRun {
            gate: gate.to_owned(),
            mode,
            ran: true,
            outcome: Some(outcome),
            reason,
            report: report.clone(),
        });
    }

    fn not_run(&mut self, gate: &str, mode: Option<DataMode>, reason: &str) {
        self.result.gates.push(GateRun {
            gate: gate.to_owned(),
            mode,
            ran: false,
            outcome: None,
            reason: Some(reason.to_owned()),
            report: None,
        });
    }

    /// The gates the run has findings in that the check does not run.
    fn not_rerun(&mut self, inputs: &Inputs, scope: &Scope) {
        let run: BTreeSet<(String, Option<DataMode>)> = self
            .result
            .gates
            .iter()
            .map(|g| (g.gate.clone(), g.mode))
            .collect();
        let left: BTreeSet<(String, Option<DataMode>)> = findings::findings(inputs)
            .iter()
            .filter(|f| f.gate != "plan" && !scope.covers(f))
            .map(|f| (f.gate.clone(), f.mode))
            .filter(|g| !run.contains(g))
            .collect();
        for (gate, mode) in left {
            self.not_run(&gate, mode, NOT_RERUN);
        }
    }

    /// The item's subjects, the checks that pass now, and the regressions.
    fn judge(&mut self, before: &Inputs, after: &Inputs, scope: &Scope) {
        let in_scope = |inputs: &Inputs| -> BTreeMap<Identity, Finding> {
            findings::findings(inputs)
                .into_iter()
                .filter(|f| f.gate != "g1" && scope.covers(f))
                .map(|f| (identity(&f), f))
                .collect()
        };
        let was = in_scope(before);
        let is = in_scope(after);
        let assembled = (before.source == Source::App)
            .then(|| util::read_json::<G4aReport>(&before.dir.join("reports/g4a.json")).ok())
            .flatten();
        let prior_outlines = |worksheet: &str| {
            before
                .worksheets
                .iter()
                .find(|w| w.worksheet == worksheet)
                .map(|w| w.painted_outlines_fixture.as_slice())
                .or_else(|| {
                    assembled
                        .as_ref()?
                        .worksheets
                        .iter()
                        .find(|w| w.worksheet == worksheet)
                        .map(|w| w.painted_outlines.as_slice())
                })
                .unwrap_or_default()
        };
        let reference = |f: &Finding| CheckRef {
            gate: f.gate.clone(),
            check: f.check.clone(),
            mode: f.mode,
            subject: f.subject.clone(),
            key: f.key.clone(),
        };
        let unique = |list: Vec<CheckRef>| -> Vec<CheckRef> {
            list.into_iter()
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect()
        };
        self.result.now_pass = unique(
            was.iter()
                .filter(|(id, f)| {
                    !is.contains_key(*id)
                        && (f.key != "g4a|paintedOutline"
                            || scope.outline(&f.subject, prior_outlines(&f.subject)).0
                                == CheckOutcome::Pass)
                })
                .map(|(_, f)| reference(f))
                .collect(),
        );
        let mut regressions: Vec<CheckRef> = is
            .iter()
            .filter(|(id, _)| !was.contains_key(*id))
            .map(|(_, f)| reference(f))
            .collect();
        for run in &self.result.g1 {
            if run.before == Some(GateOutcome::Pass) && run.outcome == GateOutcome::Fail {
                regressions.push(CheckRef {
                    gate: "g1".into(),
                    check: "values".into(),
                    mode: None,
                    subject: run.worksheet.clone(),
                    key: "g1|values".into(),
                });
            }
        }
        self.result.regressions = unique(regressions);
        let subjects: Vec<SubjectOutcome> = self
            .item
            .subjects
            .iter()
            .map(|s| self.subject(s, &is, scope, prior_outlines(&s.subject)))
            .collect();
        self.result.subjects = subjects;
    }

    fn subject(
        &self,
        s: &Subject,
        after: &BTreeMap<Identity, Finding>,
        scope: &Scope,
        prior_outlines: &[G4aOutline],
    ) -> SubjectOutcome {
        let (outcome, reason) = self.subject_outcome(s, after, scope, prior_outlines);
        SubjectOutcome {
            subject: s.subject.clone(),
            worksheet: s.worksheet.clone(),
            shape: s.shape.clone(),
            outcome,
            reason,
        }
    }

    fn subject_outcome(
        &self,
        s: &Subject,
        after: &BTreeMap<Identity, Finding>,
        scope: &Scope,
        prior_outlines: &[G4aOutline],
    ) -> (CheckOutcome, Option<String>) {
        let item = self.item;
        let lines: Vec<&Finding> = item
            .lines
            .iter()
            .filter(|f| f.subject == s.subject)
            .collect();
        if matches!(item.class, ItemClass::Query | ItemClass::Data) {
            let run = s
                .worksheet
                .as_ref()
                .and_then(|w| self.result.g1.iter().find(|r| &r.worksheet == w));
            return match run {
                Some(r) => (
                    match r.outcome {
                        GateOutcome::Pass => CheckOutcome::Pass,
                        GateOutcome::Fail => CheckOutcome::Fail,
                        GateOutcome::NotEvaluable => CheckOutcome::NotEvaluable,
                    },
                    r.reason.clone(),
                ),
                None => (
                    CheckOutcome::NotEvaluable,
                    Some("no worksheet to run the query of".into()),
                ),
            };
        }
        if matches!(
            item.class,
            ItemClass::Unserved | ItemClass::NotEvaluated | ItemClass::Recapture
        ) {
            return (
                CheckOutcome::NotEvaluable,
                item.reason
                    .clone()
                    .or_else(|| Some("listed only: no edit of the app settles it".into())),
            );
        }
        if item.gate == "plan" {
            let Some(worksheet) = &s.worksheet else {
                return (CheckOutcome::NotEvaluable, Some("no worksheet".into()));
            };
            if !scope.fixture {
                return (
                    CheckOutcome::NotEvaluable,
                    Some("the fixture gates did not run".into()),
                );
            }
            if !scope.worksheets.contains(worksheet) {
                return (
                    CheckOutcome::Fail,
                    Some("no edit reaches a page that shows the worksheet".into()),
                );
            }
            let differs = after.values().any(|f| {
                f.mode == Some(DataMode::Fixture) && f.worksheet.as_ref() == Some(worksheet)
            });
            return if differs {
                (
                    CheckOutcome::Fail,
                    Some("the fixture gates still find differences on the worksheet".into()),
                )
            } else {
                (
                    CheckOutcome::Pass,
                    Some(
                        "nothing the fixture gates measure differs on the worksheet; the part \
                         itself is judged only as far as they measure it"
                            .into(),
                    ),
                )
            };
        }
        let fixture_lines: Vec<&&Finding> = lines
            .iter()
            .filter(|f| f.mode.is_none() || f.mode == Some(DataMode::Fixture))
            .collect();
        if fixture_lines.is_empty() {
            return (
                CheckOutcome::NotEvaluable,
                Some(
                    "found in live mode only, which `repair check` does not run; \
                     `rayfin-migrate run` judges it again"
                        .into(),
                ),
            );
        }
        if !fixture_lines.iter().any(|f| scope.covers(f)) {
            let why = match item.gate.as_str() {
                "g4a" | "g4b" | "g4c" if !scope.fixture => "the fixture gates did not run",
                "g4a" | "g4b" | "g4c" => "no edit reaches its page",
                "g2" => "G2 did not run",
                "domains" => DOMAINS_NOT_RERUN,
                _ => NOT_RERUN,
            };
            let outcome = if why == "no edit reaches its page" {
                CheckOutcome::Fail
            } else {
                CheckOutcome::NotEvaluable
            };
            return (outcome, Some(why.to_owned()));
        }
        let mode = fixture_lines.first().and_then(|f| f.mode);
        let still = after.contains_key(&(item.key.clone(), mode, s.subject.clone()));
        if item.key == "g4a|paintedOutline" && !still {
            return scope.outline(&s.subject, prior_outlines);
        }
        let live = lines.iter().any(|f| f.mode == Some(DataMode::Live));
        match (still, live) {
            (true, _) => (CheckOutcome::Fail, Some("still found".into())),
            (false, true) => (
                CheckOutcome::Pass,
                Some(
                    "passes on fixtures; found in live mode too, which `rayfin-migrate run` \
                     judges again"
                        .into(),
                ),
            ),
            (false, false) => (CheckOutcome::Pass, None),
        }
    }

    fn finish_fail(mut self, why: &str) -> Result<RepairCheck, Error> {
        self.result.outcome = CheckOutcome::Fail;
        self.result.item_outcome = CheckOutcome::Fail;
        self.result.reason = Some(why.to_owned());
        self.result.summary = format!("fail: {why}");
        self.write_result()
    }

    fn finish_not_evaluable(mut self, why: &str) -> Result<RepairCheck, Error> {
        self.result.outcome = CheckOutcome::NotEvaluable;
        self.result.item_outcome = CheckOutcome::NotEvaluable;
        self.result.reason = Some(why.to_owned());
        self.result.summary = format!("not finished: {why}");
        self.write_result()
    }

    fn write_result(mut self) -> Result<RepairCheck, Error> {
        self.result.notes = std::mem::take(&mut self.notes);
        util::write_json(&self.out.join("check.json"), &self.result)?;
        Ok(self.result)
    }

    fn finish(mut self) -> Result<RepairCheck, Error> {
        let mut shapes: BTreeMap<Option<String>, ShapeTally> = BTreeMap::new();
        for s in &self.result.subjects {
            let t = shapes.entry(s.shape.clone()).or_insert_with(|| ShapeTally {
                shape: s.shape.clone(),
                pass: 0,
                fail: 0,
                not_evaluable: 0,
            });
            match s.outcome {
                CheckOutcome::Pass => t.pass += 1,
                CheckOutcome::Fail => t.fail += 1,
                CheckOutcome::NotEvaluable => t.not_evaluable += 1,
            }
        }
        let mut shapes: Vec<ShapeTally> = shapes.into_values().collect();
        shapes.sort_by(|a, b| (a.shape.is_none(), &a.shape).cmp(&(b.shape.is_none(), &b.shape)));
        self.result.shapes = shapes;
        let subjects = &self.result.subjects;
        let count = |o: CheckOutcome| subjects.iter().filter(|s| s.outcome == o).count();
        let (pass, fail, open, total) = (
            count(CheckOutcome::Pass),
            count(CheckOutcome::Fail),
            count(CheckOutcome::NotEvaluable),
            subjects.len(),
        );
        let first_open = subjects
            .iter()
            .find(|s| s.outcome == CheckOutcome::NotEvaluable)
            .and_then(|s| s.reason.clone())
            .unwrap_or_else(|| "the item has no subject to judge".into());
        self.result.item_outcome = if fail > 0 {
            CheckOutcome::Fail
        } else if open > 0 || total == 0 {
            CheckOutcome::NotEvaluable
        } else {
            CheckOutcome::Pass
        };
        let regressions = self.result.regressions.len();
        self.result.outcome = if self.result.item_outcome == CheckOutcome::Fail || regressions > 0 {
            CheckOutcome::Fail
        } else {
            self.result.item_outcome
        };
        let by_shape = |pick: fn(&ShapeTally) -> usize| {
            let parts: Vec<String> = self
                .result
                .shapes
                .iter()
                .filter(|t| pick(t) > 0)
                .map(|t| format!("{}: {}", t.shape.as_deref().unwrap_or("other"), pick(t)))
                .collect();
            if parts.len() > 1 || self.result.shapes.len() > 1 {
                format!(" ({})", parts.join(", "))
            } else {
                String::new()
            }
        };
        let mut summary = match self.result.outcome {
            CheckOutcome::Pass => "pass: ".to_owned(),
            CheckOutcome::Fail => "fail: ".to_owned(),
            CheckOutcome::NotEvaluable => {
                let summary = format!("not finished: {first_open}; ");
                self.result.reason = Some(first_open);
                summary
            }
        };
        summary.push_str(&format!("{pass} of {total} subject(s) pass"));
        if fail > 0 {
            summary.push_str(&format!(", {fail} fail{}", by_shape(|t| t.fail)));
        }
        if open > 0 {
            summary.push_str(&format!(
                ", {open} not evaluable{}",
                by_shape(|t| t.not_evaluable)
            ));
        }
        summary.push_str(&match regressions {
            0 => "; no regression".to_owned(),
            1 => "; 1 regression".to_owned(),
            n => format!("; {n} regressions"),
        });
        self.result.summary = summary;
        self.write_result()
    }
}

#[cfg(test)]
mod tests {
    use rfm_ir::gates::{ColumnMapping, ColumnRule};
    use serde_json::json;

    use super::super::items;
    use super::super::tests::{g4b, g4c, guide_colours, inputs};
    use super::*;

    fn changed(paths: &[&str]) -> Edits {
        Edits {
            changed: paths.iter().map(|p| (*p).to_owned()).collect(),
            ..Edits::default()
        }
    }

    fn column(id: &str, data_type: &str) -> Column {
        Column {
            field_name: id.to_owned(),
            field_id: Some(id.to_owned()),
            data_type: data_type.to_owned(),
        }
    }

    #[test]
    fn a_run_is_judged_again_only_by_the_program_that_made_it() {
        let dir = tempfile::tempdir().expect("temp dir");
        let mut inputs = inputs();
        inputs.source = Source::Run;
        inputs.dir = dir.path().to_path_buf();
        inputs.tool = Some("0.1.0 (abc123)".into());
        let unrecorded = other_evaluator(&inputs, "1111").expect("refused");
        assert!(unrecorded.contains("records no key"), "{unrecorded}");
        assert!(unrecorded.contains("0.1.0 (abc123)"), "{unrecorded}");
        util::write(&dir.path().join(crate::EVALUATOR_KEY), "2222\n").expect("key");
        let other = other_evaluator(&inputs, "1111").expect("refused");
        assert!(
            other.contains("begins 2222") && other.contains("begins 1111"),
            "{other}"
        );
        assert_eq!(other_evaluator(&inputs, "2222"), None);
    }

    #[test]
    fn the_brief_forbids_fixtures_manifests_records_and_accepted_deviations_only() {
        let edits = Edits {
            added: vec!["accepted-deviations.yaml".into()],
            changed: vec![
                "packages/frontend/fixtures/totals.json".into(),
                "packages/frontend/package.json".into(),
                "packages/frontend/src/sheets/Totals.tsx".into(),
                "packages/frontend/src/queries/totals.dax".into(),
            ],
            removed: vec!["migration/source-map.json".into()],
        };
        let refused: Vec<String> = forbidden(&edits).into_iter().map(|f| f.path).collect();
        assert_eq!(
            refused,
            [
                "accepted-deviations.yaml",
                "packages/frontend/fixtures/totals.json",
                "packages/frontend/package.json",
                "migration/source-map.json",
            ]
        );
    }

    #[test]
    fn a_sheet_file_reaches_the_pages_that_show_it() {
        let inputs = inputs();
        let input = inputs.input.as_ref().expect("input");
        let one = reach(
            input,
            &inputs.map,
            &changed(&["packages/frontend/src/sheets/SalesByRegion.tsx"]),
        );
        assert!(!one.everything, "{one:?}");
        assert_eq!(one.dashboards, ["Overview"]);
        let two = reach(
            input,
            &inputs.map,
            &changed(&["packages/frontend/src/sheets/MonthlySales.tsx"]),
        );
        assert_eq!(
            two.dashboards,
            ["Overview", "Monthly Sales"],
            "its own page too"
        );
    }

    #[test]
    fn a_file_without_a_page_or_outside_the_map_reaches_every_page() {
        let inputs = inputs();
        let input = inputs.input.as_ref().expect("input");
        let all: Vec<String> = input.dashboards.iter().map(|d| d.name.clone()).collect();
        for path in [
            "packages/frontend/src/App.tsx",
            "packages/frontend/src/written-by-hand.ts",
        ] {
            let r = reach(
                input,
                &inputs.map,
                &changed(&[path, "packages/frontend/src/sheets/SalesByRegion.tsx"]),
            );
            assert!(r.everything, "{path}: {r:?}");
            assert_eq!(r.dashboards, all, "{path}");
            assert_eq!(r.reasons.len(), 1, "{path}: {:?}", r.reasons);
            assert!(r.reasons[0].contains(path), "{:?}", r.reasons);
        }
    }

    #[test]
    fn pages_the_check_did_not_open_do_not_decide_g4b_or_g4a() {
        let inputs = inputs();
        let mut scoped = inputs.input.clone().expect("input");
        scoped.dashboards.retain(|d| d.name == "Overview");
        let not_opened = json!({"reason": "noRender", "message": "not opened"});
        let mut b: G4bReport = serde_json::from_value(json!({
            "app": "golden-orders", "outcome": "notEvaluable",
            "dashboards": [
                {"dashboard": "Overview", "outcome": "pass",
                 "counts": {"drawn": 7, "compared": 7, "unreported": 0, "undrawnObjects": 0, "passing": 7}},
                {"dashboard": "Details", "outcome": "notEvaluable", "notEvaluable": not_opened,
                 "counts": {"drawn": 0, "compared": 0, "unreported": 0, "undrawnObjects": 0, "passing": 0}}
            ]
        }))
        .expect("G4b report");
        let mut a: G4aReport = serde_json::from_value(json!({
            "app": "golden-orders", "outcome": "fail",
            "worksheets": [
                {"worksheet": "Totals", "chart": "totals", "outcome": "pass"},
                {"worksheet": "Segment Summary", "chart": "segment-summary", "outcome": "fail"}
            ]
        }))
        .expect("G4a report");
        reached_part(&mut b, &mut a, &scoped, &g4::Render::default());
        assert_eq!(
            (b.outcome, b.not_evaluable.is_none()),
            (GateOutcome::Pass, true)
        );
        assert_eq!(b.dashboards.len(), 1);
        assert_eq!((a.outcome, a.worksheets.len()), (GateOutcome::Pass, 1));
    }

    #[test]
    fn a_column_no_field_carries_is_ignored_and_a_carried_one_kept() {
        let mut mapping = ColumnMapping::new(vec![ColumnRule::new("[none:Region:nk]", "Region")]);
        unshown(
            &mut mapping,
            &[
                column("[none:Region:nk]", "string"),
                column("[sum:Sales:qk]", "float"),
            ],
        );
        assert_eq!(mapping.columns.len(), 2);
        assert_eq!(mapping.columns[0].candidate.as_deref(), Some("Region"));
        assert_eq!(mapping.columns[1].oracle, "[sum:Sales:qk]");
        assert!(mapping.columns[1].ignore.is_some());
    }

    #[test]
    fn a_field_finds_its_column_whatever_its_kind_suffix_only_when_one_matches() {
        let oracle = [
            column("[none:Region:nk]", "string"),
            column("[yr:Order Date:ok]", "int"),
            column("[yr:Order Date:qk]", "int"),
        ];
        let found = |id: &str| oracle_column(&oracle, id).and_then(|c| c.field_id.as_deref());
        assert_eq!(found("[none:Region:nk]"), Some("[none:Region:nk]"));
        assert_eq!(found("[none:Region:ok]"), Some("[none:Region:nk]"));
        assert_eq!(found("[yr:Order Date:qk]"), Some("[yr:Order Date:qk]"));
        assert_eq!(
            found("[yr:Order Date:nk]"),
            None,
            "two columns of that field"
        );
        assert_eq!(found(""), None);
    }

    #[test]
    fn a_capture_or_rendered_view_other_than_the_runs_is_refused() {
        let dir = tempfile::tempdir().expect("temp dir");
        let capture = dir.path().join("orders.json");
        std::fs::write(&capture, b"{}").expect("write");
        let mut inputs = inputs();
        inputs.source = Source::Run;
        let refused = |r: Result<(), Error>| matches!(r, Err(Error::Usage(_)));
        assert!(
            refused(same_capture(&capture, &inputs)),
            "the run read none"
        );
        assert!(
            refused(same_evidence(&capture, &inputs)),
            "the run read none"
        );
        inputs.capture_sha256 = Some(util::sha256(b"{}"));
        inputs.evidence_sha256 = Some(util::sha256(b"[]"));
        assert!(same_capture(&capture, &inputs).is_ok());
        assert!(refused(same_evidence(&capture, &inputs)), "another file");
    }

    #[test]
    fn the_check_names_the_rendered_view_unless_it_is_beside_the_capture() {
        let dir = tempfile::tempdir().expect("temp dir");
        let capture = dir.path().join("orders.json");
        let beside = dir.path().join("orders.evidence.json");
        let elsewhere = dir.path().join("view.json");
        std::fs::write(&capture, b"{}").expect("write");
        let mut inputs = inputs();
        inputs.g4c = vec![(DataMode::Fixture, guide_colours())];
        let item = items(&inputs).into_iter().next().expect("an item");
        inputs.capture_sha256 = Some(util::sha256(b"{}"));
        inputs.evidence_sha256 = Some(util::sha256(b"[]"));
        let args = |evidence: Option<&Path>| check_args(&inputs, &item, Some(&capture), evidence).0;
        assert_eq!(
            check_args(&inputs, &item, Some(&capture), None).1,
            ["--evidence"]
        );
        assert_eq!(
            args(Some(&elsewhere)),
            format!(
                "--item {} --capture {} --evidence {}",
                item.id,
                capture.display(),
                elsewhere.display()
            )
        );
        assert!(args(None).ends_with(" --evidence <Tableau's rendered view the run read>"));
        std::fs::write(&beside, b"[]").expect("write");
        assert_eq!(
            args(Some(&beside)),
            format!("--item {} --capture {}", item.id, capture.display())
        );
    }

    #[test]
    fn an_outline_failure_is_not_repaired_without_a_passing_outline_check() {
        let mut before = inputs();
        before.failed = serde_json::from_value(json!([{
            "gate": "g4a", "mode": "fixture", "subject": "Sales by Region",
            "check": "paintedOutline", "message": "the painted feature has the wrong ID"
        }]))
        .unwrap();
        before.worksheets = serde_json::from_value(json!([{
            "worksheet": "Sales by Region", "planned": true, "dax": true,
            "paintedOutlinesFixture": [{
                "dashboard": "Overview", "layer": 0, "outcome": "fail",
                "expected": 1, "rendered": 1, "matched": 0
            }]
        }]))
        .unwrap();
        let item = items(&before).into_iter().next().unwrap();
        let mut scope = Scope {
            g2: false,
            fixture: true,
            marks: BTreeMap::new(),
            dashboards: BTreeSet::from(["Overview".to_owned()]),
            worksheets: BTreeSet::from(["Sales by Region".to_owned()]),
            g1: BTreeSet::new(),
        };
        let mut c = Checked::new(&before, &item, Path::new("out/check"), "evaluator");
        c.judge(&before, &inputs(), &scope);
        assert_eq!(
            c.result.subjects[0].outcome,
            CheckOutcome::NotEvaluable,
            "another edit on this page is not evidence that the outline was repaired"
        );
        assert!(c.result.now_pass.is_empty());
        for (dashboard, outline, not_checked, expected) in [
            ("Overview", "fail", false, CheckOutcome::Fail),
            (
                "Overview",
                "notEvaluable",
                false,
                CheckOutcome::NotEvaluable,
            ),
            ("Overview", "notEvaluable", true, CheckOutcome::NotEvaluable),
            ("Another page", "pass", false, CheckOutcome::NotEvaluable),
            ("Overview", "pass", false, CheckOutcome::Pass),
        ] {
            scope.dashboards = BTreeSet::from([dashboard.to_owned()]);
            scope.marks.insert(
                "Sales by Region".into(),
                serde_json::from_value(json!([{
                    "dashboard": dashboard, "layer": 0, "outcome": outline,
                    "expected": 1, "rendered": 1, "matched": usize::from(outline == "pass"),
                    "notChecked": not_checked, "details": ["outline evidence"]
                }]))
                .unwrap(),
            );
            c.judge(&before, &inputs(), &scope);
            assert_eq!(
                c.result.subjects[0].outcome, expected,
                "{dashboard}: {outline}"
            );
            assert_eq!(
                c.result.now_pass.len(),
                usize::from(expected == CheckOutcome::Pass)
            );
        }
    }

    #[test]
    fn subjects_that_pass_now_and_a_new_difference_on_a_reached_page_are_told_apart() {
        let mut before = inputs();
        before.g4c = vec![(DataMode::Fixture, guide_colours())];
        let item = items(&before).into_iter().next().expect("an item");
        let mut after = inputs();
        after.g4c = vec![(
            DataMode::Fixture,
            g4c(&[("monthly-sales", 10, "legend zone 12: entry 2")]),
        )];
        after.g4b = vec![(
            DataMode::Fixture,
            g4b("totals", 3, "rectangle", "drawn 12 px lower than Tableau"),
        )];
        let scope = Scope {
            g2: false,
            fixture: true,
            marks: BTreeMap::new(),
            dashboards: BTreeSet::from(["Overview".to_owned()]),
            worksheets: BTreeSet::new(),
            g1: BTreeSet::new(),
        };
        let mut c = Checked::new(&before, &item, Path::new("out/check"), "evaluator");
        c.judge(&before, &after, &scope);
        let outcomes: Vec<(&str, CheckOutcome)> = c
            .result
            .subjects
            .iter()
            .map(|s| (s.subject.as_str(), s.outcome))
            .collect();
        assert_eq!(
            outcomes,
            [
                ("Overview/sales-by-region", CheckOutcome::Pass),
                ("Overview/monthly-sales", CheckOutcome::Fail),
            ]
        );
        let now_pass: Vec<&str> = c
            .result
            .now_pass
            .iter()
            .map(|r| r.subject.as_str())
            .collect();
        assert_eq!(now_pass, ["Overview/sales-by-region"]);
        let regressions: Vec<(&str, &str)> = c
            .result
            .regressions
            .iter()
            .map(|r| (r.gate.as_str(), r.subject.as_str()))
            .collect();
        assert_eq!(regressions.len(), 1, "{regressions:?}");
        assert_eq!(regressions[0].0, "g4b");
    }

    #[test]
    fn a_filter_controls_values_are_not_finished_until_a_run_judges_them_never_failed() {
        let mut before = inputs();
        before.failed = serde_json::from_value(json!([{
            "gate": "domains", "subject": "Sales by Region",
            "check": "domain:[federated.golden].[none:Region:nk]",
            "message": "the control lists 4 value(s) where its worksheet's page shows 5"
        }]))
        .expect("failed checks");
        let item = items(&before).into_iter().next().expect("an item");
        let scope = Scope {
            g2: true,
            fixture: true,
            marks: BTreeMap::new(),
            dashboards: BTreeSet::from(["Overview".to_owned()]),
            worksheets: BTreeSet::from(["Sales by Region".to_owned()]),
            g1: BTreeSet::from(["Sales by Region".to_owned()]),
        };
        let mut c = Checked::new(&before, &item, Path::new("out/check"), "evaluator");
        c.judge(&before, &inputs(), &scope);
        let outcomes: Vec<(CheckOutcome, Option<&str>)> = c
            .result
            .subjects
            .iter()
            .map(|s| (s.outcome, s.reason.as_deref()))
            .collect();
        assert_eq!(
            outcomes,
            [(CheckOutcome::NotEvaluable, Some(DOMAINS_NOT_RERUN))]
        );
        assert!(c.result.regressions.is_empty());
    }
}
