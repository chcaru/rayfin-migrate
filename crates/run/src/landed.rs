//! The gates on the app as it lands in the fleet.
//!
//! The run's gates judge the tool's untouched output. When a regeneration keeps hand edits, what
//! lands is a merge of that output with a person's changes: an edit can break a gate, and two
//! correct sides can merge into something wrong. So the gates that need nothing but the app and
//! the capture run again on the landed app: G6 (it builds, lints, tests and keeps its format),
//! and G4b and G4a on fixtures. Their result is reported next to the result on the tool's output,
//! never in its place, and a gate whose outcome differs between the two is listed as changed by
//! hand with the files involved. A person who changed a chart on purpose fails G4a against
//! Tableau; that is a deviation for them to accept, not a defect of the tool, so only G6 on the
//! landed app counts as a problem of the run (the app as it lands does not build).
//!
//! With accepted deviations ([`crate::accepted`]): the landed G6 is a fleet check, like the
//! fleet's own checks, and no entry can accept it. The landed G4 checks are matched against the
//! same entries as the tool's output, for display only, so a check a person accepted reads
//! *fail, accepted* in both tables; a G4 failure on the landed app never fails the run either way.
//!
//! The live gates, G5 and the deployment are not run again: they need Fabric and judge the data
//! path and the service, which hand edits inside the app do not change.
//!
//! The modules gate is one more fixture gate here, under the same rule: a query module a person
//! changed answers differently from the plan's in some state, which the landed modules gate
//! reports (the module marked changed by hand) and [`differ`] lists, as it does a redrawn chart;
//! it never fails the run. A partial module is the plan's, which hand edits do not change: its
//! unserved checks are carried over from the tool's output.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use rfm_ir::app::AppInput;
use rfm_ir::gates::{
    DataMode, DeviationEntry, FailedCheck, G4aReport, G4bReport, G6Report, G6StepKind, GateCard,
    GateId, GateOutcome, LandedGates, ModuleConformanceReport, Regeneration, Tally,
};
use rfm_ir::oracle::OracleCapture;
use rfm_validate::gates::toolchain::NodeToolchain;
use rfm_validate::gates::{g4, g6, modules};
use serde_json::Value;

use crate::score::{self, Results};
use crate::{Error, accepted, fleet};

/// The reports of the gates on the landed app, relative to the run's output directory.
pub const G6_REPORT: &str = "reports/landed/g6.json";
/// G4b on fixtures, on the landed app.
pub const G4B_REPORT: &str = "reports/landed/g4b.fixture.json";
/// G4a on fixtures, on the landed app.
pub const G4A_REPORT: &str = "reports/landed/g4a.fixture.json";
/// The modules gate, on the landed app.
pub const MODULES_REPORT: &str = "reports/landed/modules.json";

/// What the modules gate on the landed app needs, when the tool's output was judged by it.
pub struct ModulesRequest {
    /// The app's assembly input on disk (`app-input.json`), to tell a module changed by hand.
    pub input: PathBuf,
    /// The workbook's conformance states, as the data path wrote them.
    pub cases: PathBuf,
    /// The tool's output's unserved checks (`module:<case>`): a partial module's, which hand
    /// edits do not change.
    pub partial: Vec<FailedCheck>,
}

/// What the gates on the landed app need.
pub struct Request<'a> {
    /// The fleet checkout, with the landing staged on `migrate/<slug>`.
    pub root: &'a Path,
    /// The app's slug.
    pub slug: &'a str,
    /// The assembly input the tool's output was generated from.
    pub input: &'a AppInput,
    /// The capture the fixture gates compare with.
    pub capture: Option<&'a OracleCapture>,
    /// The original source model and packages used to check filled map outlines, when available.
    pub geography: Option<(&'a rfm_ir::semantic::SemanticModel, &'a Path)>,
    /// Tableau's rendered view: G4b compares a worksheet tab's rectangles with it.
    pub view: &'a g4::TableauView,
    /// Node.
    pub toolchain: &'a NodeToolchain,
    /// The assembler's command line script, for G6's format check.
    pub assembler: PathBuf,
    /// How the landing combined the output with `main`.
    pub regeneration: &'a Regeneration,
    /// The app's accepted deviations, read from `main`: they mark the landed G4 checks they
    /// cover, never the landed G6.
    pub accepted: Option<&'a accepted::Loaded>,
    /// The modules gate's inputs; `None` when no module of the app reads an input, so that each
    /// has the one state G4 judges.
    pub modules: Option<ModulesRequest>,
}

/// The gates on the landed app, and their reports to write.
pub struct Run {
    /// The summary for the scorecard.
    pub gates: LandedGates,
    /// The reports, by path relative to the output directory.
    pub reports: Vec<(&'static str, Value)>,
}

/// Why the gates on the landed app are not run, when they are not: the landed app is the tool's
/// output, gated by the run itself.
pub fn not_needed(regeneration: Option<&Regeneration>, nothing: bool) -> Option<&'static str> {
    if nothing {
        return Some("nothing was landed");
    }
    match regeneration {
        Some(regen) if regen.hand_edits => None,
        Some(_) => Some(
            "the landed app is the tool's untouched output (no hand edits were kept): the run's \
             gates are its gates",
        ),
        None => Some("nothing was landed"),
    }
}

/// Runs G6 and the fixture gates on `apps/<slug>` in the checkout. With unresolved conflicts
/// nothing is run: the app holds conflict markers and is not yet anything to judge.
///
/// # Errors
///
/// When the workspace cannot be installed or the checkout cannot be read or restored.
pub fn run(request: &Request<'_>) -> Result<Run, Error> {
    let regen = request.regeneration;
    if !regen.conflicts.is_empty() {
        let why = format!(
            "not run: the merged app has {} unresolved conflict{}; resolve them on the branch and \
             the fleet's checks judge it",
            regen.conflicts.len(),
            if regen.conflicts.len() == 1 { "" } else { "s" }
        );
        let gates = [
            (GateId::G6, None),
            (GateId::G4b, Some(DataMode::Fixture)),
            (GateId::G4a, Some(DataMode::Fixture)),
        ]
        .into_iter()
        .chain(request.modules.as_ref().map(|_| (GateId::Modules, None)))
        .map(|(gate, mode)| GateCard {
            gate,
            mode,
            outcome: None,
            reason: Some(why.clone()),
            passing: None,
            accepted: None,
            report: None,
            coverage: None,
        })
        .collect();
        return Ok(Run {
            gates: LandedGates {
                gates,
                differ: Vec::new(),
                failed_checks: Vec::new(),
            },
            reports: Vec::new(),
        });
    }
    let root = request.root;
    fleet::install_with_app(root, request.slug, request.toolchain)?;
    let app = root.join("apps").join(request.slug);
    let before = fleet::git_status(root)?;
    let prefix = &request.input.app.env_prefix;
    let g6_run = g6::run(&g6::G6Options {
        app: app.clone(),
        toolchain: request.toolchain.clone(),
        assembler: request.assembler.clone(),
        env: vec![
            (
                format!("{prefix}_MODEL_WORKSPACE_ID"),
                crate::NIL.to_owned(),
            ),
            (format!("{prefix}_MODEL_ID"), crate::NIL.to_owned()),
        ],
    });
    let built = g6_run
        .report
        .steps
        .iter()
        .any(|s| s.step == G6StepKind::FixtureBuild && s.exit_code == Some(0));
    let render = g4::render(&g4::RenderOptions {
        input: request.input,
        app: app.clone(),
        built,
        evidence: true,
        screenshot: false,
    });
    let b = g4::g4b(request.input, request.capture, request.view, &render);
    let a = g4::g4a_with_geography(
        request.input,
        request.capture,
        &render,
        &BTreeMap::new(),
        &BTreeMap::new(),
        request.geography,
    );
    let conformance = request.modules.as_ref().map(|m| {
        let report = modules::run(&modules::ModulesOptions {
            toolchain: request.toolchain.clone(),
            assembler: request.assembler.clone(),
            input: m.input.clone(),
            app: app.clone(),
            cases: m.cases.clone(),
        });
        (report, m.partial.as_slice())
    });
    let after = fleet::git_status(root)?;
    let mut left = None;
    if after != before {
        // What the gates left is not the person's and not the tool's: it must not be committed.
        let path = format!("apps/{}", request.slug);
        fleet::restore(root, &path)?;
        left = Some(format!(
            "the gates left files in the app that the fleet's .gitignore does not cover; they \
             were removed before the commit:\n{after}"
        ));
    }
    let gates = summarize(
        &g6_run.report,
        &a,
        &b,
        conformance.as_ref().map(|(r, p)| (r, *p)),
        request.accepted,
        left,
    );
    let to_value = |v: Result<Value, serde_json::Error>| v.map_err(|e| Error::Step(e.to_string()));
    let mut reports = vec![
        (G6_REPORT, to_value(serde_json::to_value(&g6_run.report))?),
        (G4B_REPORT, to_value(serde_json::to_value(&b))?),
        (G4A_REPORT, to_value(serde_json::to_value(&a))?),
    ];
    if let Some((report, _)) = &conformance {
        reports.push((MODULES_REPORT, to_value(serde_json::to_value(report))?));
    }
    Ok(Run { gates, reports })
}

fn tally<T>(items: &[T], pass: impl Fn(&T) -> bool) -> Option<Tally> {
    (!items.is_empty()).then(|| Tally {
        pass: items.iter().filter(|i| pass(i)).count(),
        of: items.len(),
    })
}

/// The scorecard's summary of the gates on the landed app (G6, G4b on fixtures, G4a on
/// fixtures, and the modules gate with the tool's output's unserved checks when it was run) with
/// their failed checks. G4c is not among them: it is not run on the landed app, whose render reads
/// the evidence for G4a's check of a chart outside its zone. The G4 and modules checks an entry of
/// `accepted` covers are marked
/// accepted; the G6 checks never are. Which gates differ from the tool's output is decided with
/// the scorecard, once its own deviations are settled ([`differ`]).
pub fn summarize(
    g6: &G6Report,
    a: &G4aReport,
    b: &G4bReport,
    conformance: Option<(&ModuleConformanceReport, &[FailedCheck])>,
    accepted: Option<&accepted::Loaded>,
    left: Option<String>,
) -> LandedGates {
    let g6_card = GateCard {
        gate: GateId::G6,
        mode: None,
        outcome: Some(g6.outcome),
        reason: left,
        passing: tally(&g6.steps, |s| s.outcome == GateOutcome::Pass),
        accepted: None,
        report: Some(G6_REPORT.to_owned()),
        coverage: None,
    };
    let b_card = GateCard {
        gate: GateId::G4b,
        mode: Some(DataMode::Fixture),
        outcome: Some(b.outcome),
        reason: b.not_evaluable.as_ref().map(|n| n.message.clone()),
        passing: tally(&b.dashboards, |d| d.outcome == GateOutcome::Pass),
        accepted: None,
        report: Some(G4B_REPORT.to_owned()),
        coverage: None,
    };
    let a_card = GateCard {
        gate: GateId::G4a,
        mode: Some(DataMode::Fixture),
        outcome: Some(a.outcome),
        reason: a.not_evaluable.as_ref().map(|n| n.message.clone()),
        passing: tally(&a.worksheets, |w| w.outcome == GateOutcome::Pass),
        accepted: None,
        report: Some(G4A_REPORT.to_owned()),
        coverage: None,
    };
    let mut gates = vec![g6_card, b_card, a_card];
    let mut g4 = score::failed_checks(&Results {
        fixture: Some((a.clone(), b.clone())),
        modules: conformance.map(|(r, _)| r.clone()),
        ..Results::default()
    });
    if let Some((report, partial)) = conformance {
        g4.extend(partial.iter().cloned());
        let outcome = if !partial.is_empty() || report.outcome == GateOutcome::Fail {
            GateOutcome::Fail
        } else {
            report.outcome
        };
        let checked: Vec<_> = report
            .modules
            .iter()
            .filter(|m| m.not_run.is_none())
            .collect();
        gates.push(GateCard {
            gate: GateId::Modules,
            mode: None,
            outcome: Some(outcome),
            reason: report.not_evaluable.as_ref().map(|n| n.message.clone()),
            passing: tally(&checked, |m| {
                m.failure.is_none() && m.differences.is_empty()
            }),
            accepted: None,
            report: Some(MODULES_REPORT.to_owned()),
            coverage: None,
        });
    }
    if let Some(loaded) = accepted {
        // Which entries match nothing is the scorecard's to say, against the tool's output.
        // So it is given no evidence: nothing here is called stale or unused.
        let none = accepted::Evidence {
            gates: &[],
            worksheets: &[],
            dashboards: &[],
        };
        let _ = accepted::apply(&mut g4, loaded, none);
    }
    for card in gates.iter_mut().filter(|c| c.gate != GateId::G6) {
        let of: Vec<&FailedCheck> = g4
            .iter()
            .filter(|c| c.gate == card.gate && c.mode == card.mode)
            .collect();
        card.accepted =
            (card.outcome == Some(GateOutcome::Fail) && !of.is_empty()).then(|| Tally {
                pass: of.iter().filter(|c| c.accepted.is_some()).count(),
                of: of.len(),
            });
    }
    let mut failed_checks = score::failed_checks(&Results {
        g6: Some(g6.clone()),
        ..Results::default()
    });
    failed_checks.extend(g4);
    LandedGates {
        gates,
        differ: Vec::new(),
        failed_checks,
    }
}

/// The gates whose outcome on the landed app differs from that on the tool's output (`output`:
/// the scorecard's gates, their deviations settled), by name: changed by hand. A G4 gate that
/// fails on both but is fully accepted on one only differs too; G6 is compared by its outcome
/// alone, since nothing accepts it on the landed app.
#[must_use]
pub fn differ(landed: &[GateCard], output: &[GateCard]) -> Vec<String> {
    let key = |card: Option<&GateCard>| {
        card.map_or((None, false), |c| {
            let accepted = c.gate != GateId::G6
                && c.outcome == Some(GateOutcome::Fail)
                && c.accepted.is_some_and(|t| t.pass == t.of);
            (c.outcome, accepted)
        })
    };
    landed
        .iter()
        .filter(|card| {
            let on_output = output
                .iter()
                .find(|g| g.gate == card.gate && g.mode == card.mode);
            key(Some(card)) != key(on_output)
        })
        .map(score::gate_name)
        .collect()
}

/// Whether `entry`, which accepts nothing on the tool's output, accepts a failed check of the
/// landed app: a person's deliberate change, accepted by them. The scorecard does not list such
/// an entry as stale.
#[must_use]
pub fn accepts(landed: &LandedGates, entry: &DeviationEntry) -> bool {
    let parse = |text: &str| serde_json::Value::String(text.trim().to_owned());
    let gate = serde_json::from_value::<GateId>(parse(&entry.gate)).ok();
    let mode = entry
        .mode
        .as_deref()
        .and_then(|m| serde_json::from_value::<DataMode>(parse(m)).ok());
    landed.failed_checks.iter().any(|c| {
        c.accepted.is_some()
            && Some(c.gate) == gate
            && c.mode == mode
            && c.subject == entry.subject.trim()
            && c.check == entry.check.trim()
    })
}

/// Whether two failed checks name the same check (gate, mode, subject and check).
#[must_use]
pub fn same(a: &rfm_ir::gates::FailedCheck, b: &rfm_ir::gates::FailedCheck) -> bool {
    a.gate == b.gate && a.mode == b.mode && a.subject == b.subject && a.check == b.check
}

#[cfg(test)]
mod tests {
    use super::*;
    use rfm_ir::gates::G6Step;

    fn g6(outcome: GateOutcome) -> G6Report {
        G6Report {
            app: "app".into(),
            outcome,
            steps: vec![G6Step {
                step: G6StepKind::Build,
                outcome,
                exit_code: Some(0),
                errors: Vec::new(),
                warnings: Vec::new(),
                advisories: Vec::new(),
                retried: Vec::new(),
                threw: Vec::new(),
                not_evaluable: None,
            }],
            sheets: Vec::new(),
        }
    }

    fn g4a(worksheets: Vec<rfm_ir::gates::G4aWorksheet>) -> G4aReport {
        G4aReport {
            app: "app".into(),
            outcome: if worksheets.iter().any(|w| w.outcome == GateOutcome::Fail) {
                GateOutcome::Fail
            } else {
                GateOutcome::Pass
            },
            not_evaluable: None,
            worksheets,
        }
    }

    fn b() -> G4bReport {
        G4bReport {
            app: "app".into(),
            outcome: GateOutcome::Pass,
            not_evaluable: None,
            dashboards: Vec::new(),
        }
    }

    fn card(gate: GateId, mode: Option<DataMode>, outcome: GateOutcome) -> GateCard {
        GateCard {
            gate,
            mode,
            outcome: Some(outcome),
            reason: None,
            passing: None,
            accepted: None,
            report: None,
            coverage: None,
        }
    }

    #[test]
    fn a_gate_whose_outcome_differs_from_the_tools_output_is_listed() {
        let a = G4aReport {
            outcome: GateOutcome::Fail,
            ..g4a(Vec::new())
        };
        let landed = summarize(&g6(GateOutcome::Pass), &a, &b(), None, None, None);
        let pass = GateOutcome::Pass;
        let output = [
            card(GateId::G6, None, pass),
            card(GateId::G4b, Some(DataMode::Fixture), pass),
            card(GateId::G4a, Some(DataMode::Fixture), pass),
        ];
        assert_eq!(
            differ(&landed.gates, &output),
            vec!["G4a (fixture)".to_owned()]
        );
        assert_eq!(landed.gates.len(), 3);
        assert_eq!(landed.gates[0].report.as_deref(), Some(G6_REPORT));
    }

    #[test]
    fn an_untouched_passing_outline_is_not_changed_by_hand() {
        let map =
            |outcome| {
                g4a(vec![serde_json::from_value(serde_json::json!({
                "worksheet":"Synthetic map", "chart":"map", "outcome":outcome,
                "disagreements":[], "data":[], "paintedOutlines":[{
                    "dashboard":"Overview", "layer":0, "outcome":outcome,
                    "expected":1, "rendered":1, "matched":usize::from(outcome == "pass"),
                    "details": if outcome == "pass" { vec![] } else { vec!["wrong outline ID"] }
                }]
            })).unwrap()])
            };
        let g6 = g6(GateOutcome::Pass);
        let b = b();
        let a = map("pass");
        let generated = [
            card(GateId::G6, None, GateOutcome::Pass),
            card(GateId::G4b, Some(DataMode::Fixture), GateOutcome::Pass),
            card(GateId::G4a, Some(DataMode::Fixture), GateOutcome::Pass),
        ];
        let landed = summarize(&g6, &a, &b, None, None, None);
        assert!(landed.failed_checks.is_empty());
        assert!(differ(&landed.gates, &generated).is_empty());
        let wrong = summarize(&g6, &map("fail"), &b, None, None, None);
        assert_eq!(differ(&wrong.gates, &generated), ["G4a (fixture)"]);
    }

    #[test]
    fn a_module_changed_by_hand_is_listed_like_a_redrawn_chart_and_carries_the_partial_checks() {
        use rfm_ir::gates::{ModuleConformance, ModuleConformanceReport};
        let report = ModuleConformanceReport {
            outcome: GateOutcome::Fail,
            states: 2,
            agree: 1,
            not_run: 0,
            left_out: 0,
            not_evaluable: None,
            modules: vec![ModuleConformance {
                query: "q".into(),
                worksheet: "Sheet".into(),
                file: "packages/frontend/src/queries/q.ts".into(),
                changed_by_hand: true,
                states: 2,
                agree: 1,
                differences: Vec::new(),
                failure: Some("it answers another query in state 2".into()),
                not_run: None,
                left_out: None,
            }],
        };
        let partial = FailedCheck {
            gate: GateId::Modules,
            mode: None,
            subject: "Other".into(),
            check: "module:otherwise".into(),
            message: "unserved".into(),
            accepted: None,
        };
        let landed = summarize(
            &g6(GateOutcome::Pass),
            &g4a(Vec::new()),
            &b(),
            Some((&report, std::slice::from_ref(&partial))),
            None,
            None,
        );
        let modules = &landed.gates[3];
        assert_eq!(modules.gate, GateId::Modules);
        assert_eq!(modules.outcome, Some(GateOutcome::Fail));
        assert_eq!(modules.report.as_deref(), Some(MODULES_REPORT));
        let checks: Vec<_> = landed
            .failed_checks
            .iter()
            .filter(|c| c.gate == GateId::Modules)
            .map(|c| (c.subject.as_str(), c.check.as_str(), c.message.as_str()))
            .collect();
        assert_eq!(
            checks,
            [
                (
                    "q",
                    rfm_ir::gates::MODULE_CONFORMANCE_CHECK,
                    "it answers another query in state 2 (changed by hand)"
                ),
                ("Other", "module:otherwise", "unserved"),
            ]
        );
        // The tool's output failed only the partial module's check: the landed gate differs, as
        // a redrawn chart's G4a does.
        let pass = GateOutcome::Pass;
        let output = [
            card(GateId::G6, None, pass),
            card(GateId::G4b, Some(DataMode::Fixture), pass),
            card(GateId::G4a, Some(DataMode::Fixture), pass),
            card(GateId::Modules, None, pass),
        ];
        assert_eq!(differ(&landed.gates, &output), vec!["Modules".to_owned()]);
    }

    #[test]
    fn an_accepted_g4_check_reads_the_same_on_both_and_the_landed_g6_is_never_accepted() {
        use rfm_ir::gates::{G4aDisagreement, G4aDisagreementKind, G4aWorksheet};
        let sheet = G4aWorksheet {
            worksheet: "Sheet".into(),
            chart: "c".into(),
            outcome: GateOutcome::Fail,
            not_evaluable: None,
            fallback: None,
            disagreements: vec![G4aDisagreement {
                kind: G4aDisagreementKind::MarkType,
                layer: Some(0),
                channel: None,
                reference: None,
                tableau: Some("bar".into()),
                rendered: Some("line".into()),
            }],
            data: Vec::new(),
            painted_outlines: Vec::new(),
            references: Vec::new(),
            totals: Vec::new(),
        };
        let loaded = accepted::Loaded {
            file: "apps/x/accepted-deviations.yaml".into(),
            source: accepted::SOURCE.into(),
            commit: Some("c".into()),
            entries: accepted::parse(
                "version: 1\naccepted:\n  - gate: g4a\n    mode: fixture\n    subject: Sheet\n    check: markType\n    reason: redrawn\n    acceptedBy: A. Person\n  - gate: g6\n    subject: app\n    check: build\n    reason: no\n    acceptedBy: A. Person\n",
            )
            .unwrap(),
            error: None,
        };
        let landed = summarize(
            &g6(GateOutcome::Fail),
            &g4a(vec![sheet]),
            &b(),
            None,
            Some(&loaded),
            None,
        );
        let a = &landed.gates[2];
        assert_eq!(a.accepted, Some(Tally { pass: 1, of: 1 }));
        assert_eq!(score::gate_outcome(a), "fail, accepted");
        // The landed G6 is the fleet's check: an entry naming its failed step accepts nothing.
        assert_eq!(landed.gates[0].accepted, None);
        let g6_check = landed
            .failed_checks
            .iter()
            .find(|c| c.gate == GateId::G6)
            .unwrap();
        assert!(g6_check.accepted.is_none());

        // The same check failed and accepted on the tool's output: G4a does not differ. G6
        // passed there and fails here: it does, and it fails the run.
        let mut output_a = card(GateId::G4a, Some(DataMode::Fixture), GateOutcome::Fail);
        output_a.accepted = Some(Tally { pass: 1, of: 1 });
        let output = [
            card(GateId::G6, None, GateOutcome::Pass),
            card(GateId::G4b, Some(DataMode::Fixture), GateOutcome::Pass),
            output_a,
        ];
        assert_eq!(differ(&landed.gates, &output), vec!["G6".to_owned()]);
        // Accepted on the output, not on the landed app (another check failed by hand): it does.
        let mut open = landed.gates.clone();
        open[2].accepted = Some(Tally { pass: 1, of: 2 });
        assert_eq!(
            differ(&open, &output),
            vec!["G6".to_owned(), "G4a (fixture)".to_owned()]
        );

        // An entry for a check that failed only on the landed app accepts it there, so it is not
        // stale; the entry naming the landed G6 accepts nothing and stays stale.
        let entry = |gate: &str, mode: Option<&str>, subject: &str, check: &str| DeviationEntry {
            gate: gate.into(),
            mode: mode.map(Into::into),
            subject: subject.into(),
            check: check.into(),
            cause: None,
            reason: "r".into(),
            accepted_by: "A. Person".into(),
        };
        assert!(accepts(
            &landed,
            &entry("g4a", Some("fixture"), "Sheet", "markType")
        ));
        assert!(!accepts(
            &landed,
            &entry("g4a", Some("live"), "Sheet", "markType")
        ));
        assert!(!accepts(&landed, &entry("g6", None, "app", "build")));
    }

    #[test]
    fn the_landed_gates_run_only_on_kept_hand_edits() {
        let regen = Regeneration {
            method: rfm_ir::catalog::MergeMethod::ThreeWay,
            baseline: "t".into(),
            previous_baseline: Some("p".into()),
            hand_edits: false,
            changed_by_hand: Vec::new(),
            conflicts: Vec::new(),
        };
        assert!(not_needed(Some(&regen), false).is_some());
        assert!(not_needed(Some(&regen), true).is_some());
        let edited = Regeneration {
            hand_edits: true,
            ..regen
        };
        assert!(not_needed(Some(&edited), false).is_none());
    }
}
