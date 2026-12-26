//! The run's scorecard: built from what each step produced, with the run's verdict and the
//! pull-request description and commit message generated from it.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use rfm_ir::app::{AppInput, DashboardModule, PageShapeError, ZoneModule};
use rfm_ir::catalog::MergeMethod;
use rfm_ir::gates::{
    Acceptance, AppNotEvaluable, AppSummary, CheckScope, ConflictKind, Coverage, DashboardScore,
    DataMode, DeploySummary, DeviationEntry, Evidence, EvidenceStatus, FailedCheck, FleetSummary,
    G2_FORMAT_CHECK, G2Report, G2Worksheet, G3Report, G4aReport, G4bIssueKind, G4bReport,
    G4cReport, G5Report, G6Report, GateCard, GateId, GateOutcome, LandedGates, LibraryLayer,
    LiveDataReport, ModuleConformanceReport, RUN_SCORECARD_VERSION, RequestPath, RunResult,
    RunScorecard, SheetDomains, SheetLayer, SheetTooltips, SpeedDashboard, SpeedPath, SpeedQuery,
    SpeedSeparate, SpeedSummary, SpeedTail, StepScore, StepStatus, Tally, ToolIdentity,
    TooltipReason, TooltipStatus, TooltipsLine, TooltipsStatus, Unevaluated, UnheldDates,
    WorkbookIdentity, WorksheetScore, WorkspaceItems,
};
use rfm_ir::gates::{
    ReportEvidenceStatus, ReportOutcome, ReportPage, ReportScore, ScorecardSource,
};

use crate::accepted;
use crate::data::DataOutcome;

/// Everything the steps produced; `None` where a step did not run.
#[derive(Default)]
pub struct Results {
    /// The data path's outcome.
    pub data: Option<DataOutcome>,
    /// G0 when the data path failed after evaluating it.
    pub g0: Option<GateOutcome>,
    /// The data path's artifacts by name (`data.<name>`), relative to the run's output, also
    /// when it failed.
    pub data_artifacts: BTreeMap<String, String>,
    /// What blocks each worksheet when the data path stopped after writing its plan.
    pub data_blockers: BTreeMap<String, Vec<String>>,
    /// The worksheets that plan gave a query.
    pub data_planned: std::collections::BTreeSet<String>,
    /// The assembly input.
    pub input: Option<AppInput>,
    /// The app's worksheets ([`rfm_ir::reach::app_worksheets`]), when the app was planned.
    pub app_worksheets: Option<Vec<rfm_ir::reach::AppWorksheet>>,
    /// When the oracle's data capture was taken, when the run read one.
    pub captured_at: Option<String>,
    /// The sheets' library layers by worksheet name.
    pub layers: BTreeMap<String, SheetLayer>,
    /// G2.
    pub g2: Option<G2Report>,
    /// G6.
    pub g6: Option<G6Report>,
    /// G4a and G4b on fixtures.
    pub fixture: Option<(G4aReport, G4bReport)>,
    /// G4a, G4b and the live-data check on live data.
    pub live: Option<(G4aReport, G4bReport, LiveDataReport)>,
    /// G4c on fixtures.
    pub fixture_g4c: Option<G4cReport>,
    /// G4c on live data.
    pub live_g4c: Option<G4cReport>,
    /// What Tableau's capture read on hover, by dashboard and zone id: marks hovered and
    /// distinct tooltips seen ([`tooltip_evidence`]).
    pub tooltip_evidence: BTreeMap<(String, i64), (u32, u32)>,
    /// The modules gate's conformance half (the partial modules are read from the data plan).
    pub modules: Option<ModuleConformanceReport>,
    /// G3 on fixtures.
    pub g3_fixture: Option<G3Report>,
    /// G3 on live data.
    pub g3_live: Option<G3Report>,
    /// G5: the report of the request path closest to the deployed app that was measured.
    pub g5: Option<G5Report>,
    /// The file of that report, relative to the output directory.
    pub g5_report: Option<String>,
    /// G5 by request path measured, with each report's file.
    pub g5_paths: Vec<(String, G5Report)>,
    /// The deploy.
    pub deploy: Option<DeploySummary>,
    /// The workspace items the run created, deleted and left: the data path's, then the
    /// deploy's.
    pub items: WorkspaceItems,
    /// Landing in the fleet.
    pub fleet: Option<FleetSummary>,
    /// Why a gate did not run, by gate and mode.
    pub reasons: BTreeMap<(GateId, Option<DataMode>), String>,
    /// The deployed connector's failed checks, when it was checked in this run.
    pub connector_failures: Vec<FailedCheck>,
    /// The app's accepted deviations, when a fleet checkout was given.
    pub accepted: Option<accepted::Loaded>,
    /// The app's catalog entry on the fleet's `main`, read with the accepted deviations: the
    /// gates it evaluated are required of this run too.
    pub previous: Option<rfm_ir::catalog::CatalogEntry>,
    /// Whether the run was fixture-only ([`crate::RunOptions::fixture_only`]): the data was
    /// planned offline, and G1, the domains and every live gate were not run.
    pub fixture_only: bool,
    /// What a fixture-only run's data was planned on, when it was planned.
    pub fixture_plan: Option<rfm_ir::gates::FixturePlan>,
}

/// The run's identity.
pub struct Identity {
    /// The tool.
    pub tool: ToolIdentity,
    /// The TypeScript packages, when they were verified.
    pub packages: Option<rfm_ir::gates::PackagesIdentity>,
    /// The workbook.
    pub workbook: WorkbookIdentity,
    /// The lakehouse the data path stages into.
    pub lakehouse: String,
    /// The digest of each gate's rules the run judges with ([`crate::rules`]).
    pub rules: BTreeMap<String, String>,
}

/// Builds the scorecard and decides whether the run passed.
pub fn scorecard(
    identity: Identity,
    results: &Results,
    steps: Vec<StepScore>,
    artifacts: BTreeMap<String, String>,
) -> RunScorecard {
    let input = results.input.as_ref();
    let mut placeholders: BTreeMap<String, usize> = BTreeMap::new();
    let mut omissions: BTreeMap<String, usize> = BTreeMap::new();
    let worksheets = worksheets(results, &mut placeholders, &mut omissions);
    let dashboards = dashboards(results, &mut placeholders, &mut omissions);
    let pages = tab_pages(input);
    let migrated = results
        .app_worksheets
        .as_ref()
        .zip(pages.as_ref().ok())
        .map(|(app, pages)| {
            let emitted = input.map(|_| (&placeholders, &omissions));
            let mut m = migrated(app, &worksheets, emitted, pages);
            if input.is_some() {
                let tooltips: BTreeMap<String, Option<String>> = worksheets
                    .iter()
                    .filter_map(|w| Some((w.worksheet.clone(), w.tooltips.as_ref()?.cause())))
                    .collect();
                let held: BTreeSet<String> = worksheets
                    .iter()
                    .filter(|w| !(w.planned && w.dax))
                    .map(|w| w.worksheet.clone())
                    .collect();
                m.hold_tooltips(&tooltips, &held, pages);
            }
            m
        });
    let mut diagnostics = BTreeMap::new();
    if let Some(input) = input {
        for diagnostic in input.diagnostics.iter() {
            *diagnostics
                .entry(diagnostic.code.as_str().to_owned())
                .or_default() += 1;
        }
    }
    let app = input.map(|input| {
        let mut layers = BTreeMap::from([
            ("composite".to_owned(), 0),
            ("grammar".to_owned(), 0),
            ("placeholder".to_owned(), 0),
        ]);
        for sheet in &worksheets {
            if let Some(layer) = &sheet.layer {
                *layers.entry(layer.clone()).or_default() += 1;
            }
        }
        AppSummary {
            title: input.app.title.clone(),
            package: input.app.package.clone(),
            model: results
                .data
                .as_ref()
                .map(|d| d.model.clone())
                .unwrap_or_default(),
            lakehouse: identity.lakehouse.clone(),
            layers,
        }
    });
    let mut card = RunScorecard {
        version: RUN_SCORECARD_VERSION,
        tool: identity.tool,
        packages: identity.packages,
        source: ScorecardSource::Tableau {
            workbook: Box::new(identity.workbook),
        },
        captured_at: results.captured_at.clone(),
        app,
        passed: false,
        result: RunResult::Failed,
        fixture_only: results.fixture_only,
        fixture_plan: results.fixture_plan.clone(),
        unevaluated: Vec::new(),
        failures: Vec::new(),
        failed_checks: Vec::new(),
        accepted_deviations: None,
        tokens: 0,
        gates: gates(results),
        dashboards,
        worksheets,
        model_print: results.data.as_ref().and_then(|d| d.prints.model.clone()),
        rules: identity.rules,
        unheld_dates: results
            .data
            .as_ref()
            .map(|d| {
                d.unheld_dates
                    .iter()
                    .map(|(table, column, count)| UnheldDates {
                        table: table.clone(),
                        column: column.clone(),
                        count: *count,
                    })
                    .collect()
            })
            .unwrap_or_default(),
        speed: results
            .g5
            .as_ref()
            .map(|report| speed(report, &results.g5_paths)),
        deploy: results.deploy.clone(),
        fleet: results.fleet.clone(),
        items: results.items.clone(),
        steps,
        placeholders,
        omissions,
        migrated,
        diagnostics,
        artifacts,
    };
    card.failed_checks = failed_checks(results);
    card.unevaluated = left_unevaluated(results);
    settle(&mut card, results.accepted.as_ref(), |card| {
        let mut failures = failures(card, results);
        if let Err(error) = &pages {
            failures.push(error.to_string());
        }
        failures
    });
    if let Some(landed) = card.fleet.as_mut().and_then(|f| f.landed.as_mut()) {
        landed.differ = crate::landed::differ(&landed.gates, &card.gates);
        if let Some(summary) = card.accepted_deviations.as_mut() {
            summary
                .stale
                .retain(|entry| !crate::landed::accepts(landed, entry));
        }
    }
    card
}

pub(crate) fn report_scorecard(
    file: String,
    tool: ToolIdentity,
    comparison: crate::ReportComparison,
    capture_digest: Option<String>,
    rules_print: String,
) -> Result<RunScorecard, rfm_ir::gates::ReportCardError> {
    let crate::ReportComparison {
        kind,
        source_digest,
        evidence_status,
        captured_at,
        page_scope,
        pages,
        excluded_pages,
        visuals,
    } = comparison;
    let unevaluated = [
        GateId::G0,
        GateId::G2,
        GateId::G3,
        GateId::G4a,
        GateId::G4b,
        GateId::G4c,
        GateId::G5,
        GateId::G6,
        GateId::LiveData,
        GateId::Connector,
        GateId::Modules,
        GateId::Domains,
    ]
    .map(|gate| Unevaluated {
        gate,
        mode: None,
        cause: "notRun".to_owned(),
        supply: "a run that evaluates this gate".to_owned(),
    })
    .into();
    let mut card = RunScorecard {
        version: RUN_SCORECARD_VERSION,
        tool,
        packages: None,
        source: ScorecardSource::Report {
            report: Box::new(ReportScore {
                file,
                kind,
                source_digest,
                evidence_status: if capture_digest.is_none() {
                    ReportEvidenceStatus::Missing
                } else {
                    evidence_status
                },
                capture_digest,
                rules_print,
                page_scope,
                pages: pages
                    .into_iter()
                    .map(|input| ReportPage {
                        input,
                        rollup: Default::default(),
                    })
                    .collect(),
                excluded_pages,
                visuals,
                rollup: Default::default(),
            }),
        },
        captured_at,
        app: None,
        passed: false,
        result: RunResult::NotFullyCompared,
        fixture_only: false,
        fixture_plan: None,
        unevaluated,
        failures: Vec::new(),
        failed_checks: Vec::new(),
        accepted_deviations: None,
        tokens: 0,
        gates: Vec::new(),
        dashboards: Vec::new(),
        worksheets: Vec::new(),
        model_print: None,
        rules: crate::rules::digests(),
        unheld_dates: Vec::new(),
        speed: None,
        deploy: None,
        fleet: None,
        items: Default::default(),
        steps: Vec::new(),
        placeholders: BTreeMap::new(),
        omissions: BTreeMap::new(),
        migrated: None,
        diagnostics: BTreeMap::new(),
        artifacts: BTreeMap::new(),
    };
    card.settle_report()?;
    Ok(card)
}

/// The report verdict shared by the page and CLI. Lists every exclusion whatever the outcome.
#[must_use]
pub fn report_verdict(card: &RunScorecard, report: &ReportScore) -> String {
    let tally = &report.rollup.visuals;
    let mut line = match tally.outcome {
        ReportOutcome::ProducedValuesFailed => {
            format!("The report did not pass: {}", card.failures.join("; "))
        }
        ReportOutcome::ProducedValuesMatched => format!(
            "All {} in-scope visuals matched substantively; not a pass",
            tally.expected_visuals
        ),
        _ => format!(
            "The report was not fully compared: {} of {} visuals matched substantively, {} all-null; {} missing pages; not a pass",
            tally.substantive_matches,
            tally.expected_visuals,
            tally.all_null_matches,
            report.rollup.missing_pages
        ),
    };
    let gates = card
        .unevaluated
        .iter()
        .map(|u| u.gate.label())
        .collect::<Vec<_>>();
    let _ = write!(line, "; gates not run: {}", gates.join(", "));
    for (heading, ids) in [
        (
            "excluded pages",
            report
                .excluded_pages
                .iter()
                .map(|e| &e.id)
                .collect::<Vec<_>>(),
        ),
        (
            "excluded visuals",
            report
                .pages
                .iter()
                .flat_map(|p| &p.input.exclusions)
                .map(|e| &e.id)
                .collect(),
        ),
    ] {
        if !ids.is_empty() {
            let names = ids
                .iter()
                .map(|id| format!("{id:?}"))
                .collect::<Vec<_>>()
                .join(", ");
            let _ = write!(line, "; {heading}: {names}");
        }
    }
    line
}

/// Applies the accepted deviations to the card's failed checks and settles the run's result:
/// failed when anything fails that no deviation accepts (`failures`, given the card with its
/// checks marked), passed, not fully evaluated when nothing failed but the card lists gates left
/// unevaluated ([`RunScorecard::unevaluated`]), passed with accepted deviations when every
/// remaining failure is an accepted check, passed otherwise.
fn settle(
    card: &mut RunScorecard,
    loaded: Option<&accepted::Loaded>,
    failures: impl FnOnce(&RunScorecard) -> Vec<String>,
) {
    card.accepted_deviations = loaded.map(|loaded| {
        let evidence = accepted::Evidence {
            gates: &card.gates,
            worksheets: &card.worksheets,
            dashboards: &card.dashboards,
        };
        accepted::apply(&mut card.failed_checks, loaded, evidence)
    });
    for gate in &mut card.gates {
        let of: Vec<&FailedCheck> = card
            .failed_checks
            .iter()
            .filter(|c| c.gate == gate.gate && (c.mode.is_none() || c.mode == gate.mode))
            .collect();
        gate.accepted =
            (gate.outcome == Some(GateOutcome::Fail) && !of.is_empty()).then(|| Tally {
                pass: of.iter().filter(|c| c.accepted.is_some()).count(),
                of: of.len(),
            });
    }
    card.failures = failures(card);
    card.passed =
        card.failures.is_empty() && card.failed_checks.is_empty() && card.unevaluated.is_empty();
    card.result = if !card.failures.is_empty() {
        RunResult::Failed
    } else if !card.unevaluated.is_empty() {
        RunResult::PassedNotFullyEvaluated
    } else if card.failed_checks.is_empty() {
        RunResult::Passed
    } else {
        RunResult::PassedWithAcceptedDeviations
    };
}

/// The subject of a check about the workbook as a whole.
pub const WORKBOOK_SUBJECT: &str = "workbook";

/// G1's check that at least one worksheet was compared with Tableau.
pub const NONE_JUDGED: &str = "noneJudged";

/// G4b's check that the page did not throw on load.
pub const PAGE_THREW: &str = "pageThrew";

/// The domain gate's check of one filter control, by its field: `domain:<field id>`.
pub const DOMAIN_CHECK: &str = "domain:";

/// What a failing control lists against what Tableau shows, in one line.
fn domain_failure(control: &crate::data::DomainCheck) -> String {
    let against = match control.rule {
        Some('a') => "its worksheet's page shows",
        _ => "Tableau lists",
    };
    match (control.listed, control.captured) {
        (Some(listed), Some(captured)) if listed == captured => format!(
            "the control lists {listed} value(s), as many as {against}, but not the same ones"
        ),
        (Some(listed), Some(captured)) => {
            format!("the control lists {listed} value(s) where {against} {captured}")
        }
        _ => format!("the control's values differ from those {against}"),
    }
}

pub(crate) const COORDINATES_NOT_COMPARED: &str = "generatedCoordinateNotCompared";
const CHECK_OUTLINES: &str =
    "generated coordinate numbers were not compared; see the separate G4a painted outline result";

fn coordinate_details(results: &Results, gate: GateId) -> Vec<String> {
    let Some((a, _, live)) = &results.live else {
        return Vec::new();
    };
    let hold = |why: &&AppNotEvaluable| {
        why.reason == rfm_ir::gates::AppNotEvaluableReason::GeneratedCoordinateNotCompared
    };
    match gate {
        GateId::G4a => a
            .worksheets
            .iter()
            .filter_map(|s| {
                s.not_evaluable
                    .iter()
                    .chain(s.data.iter().filter_map(|d| d.not_evaluable.as_ref()))
                    .find(hold)
                    .map(|w| format!("{}: {}", s.worksheet, w.message))
            })
            .collect(),
        GateId::LiveData => live
            .queries
            .iter()
            .filter_map(|q| {
                q.not_evaluable
                    .as_ref()
                    .filter(hold)
                    .map(|w| format!("{}: {}", q.query, w.message))
            })
            .collect(),
        _ => Vec::new(),
    }
}

fn append_coordinate_details(card: &mut GateCard, results: &Results) {
    let details = coordinate_details(results, card.gate);
    if details.is_empty() {
        return;
    }
    let reason = card.reason.get_or_insert_with(String::new);
    if !reason.is_empty() {
        reason.push(' ');
    }
    reason.push_str(&details.join(" "));
}

/// Gates on how the app looks or behaves that the run did not fully evaluate. Some need an
/// input the user can give: G4c in each mode it ran without a readable rendered view of Tableau,
/// and G3 in each mode it ran when the app reads an input and the capture records no scenario
/// that changes one (`noScenario`) or G3 could judge none of the scenarios it records
/// (`noScenarioJudged`, with each scenario's cause). G3 fails a run only by failing. The domain
/// gate when a filter control was not compared because the capture holds no domains
/// (`domainsNotCaptured`), or no filters of its worksheet (`filtersNotCaptured`, naming the
/// worksheets). The live generated-coordinate hold is not a missing input; G4a reports its
/// outline verdict separately. An undecided outline remains unevaluated even if another check
/// fails. The rule behind [`RunResult::PassedNotFullyEvaluated`], for `run`, `fleet run` and the
/// portfolio alike.
fn left_unevaluated(results: &Results) -> Vec<Unevaluated> {
    let mut out = Vec::new();
    for gate in [GateId::G4a, GateId::LiveData] {
        if !coordinate_details(results, gate).is_empty() {
            out.push(Unevaluated {
                gate,
                mode: Some(DataMode::Live),
                cause: COORDINATES_NOT_COMPARED.to_owned(),
                supply: CHECK_OUTLINES.to_owned(),
            });
        }
    }
    for (mode, report) in [
        (DataMode::Fixture, results.fixture.as_ref().map(|(a, _)| a)),
        (DataMode::Live, results.live.as_ref().map(|(a, _, _)| a)),
    ] {
        if report.is_some_and(|a| {
            a.worksheets
                .iter()
                .flat_map(|w| &w.painted_outlines)
                .any(|c| !c.not_checked && c.outcome == GateOutcome::NotEvaluable)
        }) {
            out.push(Unevaluated {
                gate: GateId::G4a,
                mode: Some(mode),
                cause: OUTLINE_UNDECIDED.into(),
                supply: "the painted outline is undecided; see the reasons in G4a".into(),
            });
        }
    }
    for (mode, report) in g4c_modes(results) {
        let cause = match report.evidence.status {
            EvidenceStatus::Absent => "noEvidence",
            EvidenceStatus::Failed => "evidenceUnreadable",
            EvidenceStatus::Compared => continue,
        };
        out.push(Unevaluated {
            gate: GateId::G4c,
            mode: Some(mode),
            cause: cause.to_owned(),
            supply: SUPPLY_EVIDENCE.to_owned(),
        });
    }
    let reads_input = results.data.as_ref().is_some_and(|d| {
        d.plan
            .worksheets
            .iter()
            .any(|w| w.module.as_ref().is_some_and(|m| !m.inputs.is_empty()))
    });
    for (mode, report) in [
        (DataMode::Fixture, &results.g3_fixture),
        (DataMode::Live, &results.g3_live),
    ] {
        let Some(report) = report.as_ref().filter(|r| {
            r.not_evaluable
                .as_ref()
                .is_some_and(|n| n.reason == rfm_ir::gates::AppNotEvaluableReason::NoReference)
        }) else {
            continue;
        };
        if !reads_input {
            continue;
        }
        let (cause, supply) = if report.scenarios.is_empty() {
            ("noScenario", SUPPLY_SCENARIOS.to_owned())
        } else {
            ("noScenarioJudged", none_judged_supply(&report.scenarios))
        };
        out.push(Unevaluated {
            gate: GateId::G3,
            mode: Some(mode),
            cause: cause.to_owned(),
            supply,
        });
    }
    let uncaptured = results.data.as_ref().is_some_and(|d| {
        d.sheets
            .iter()
            .flat_map(|s| &s.domains)
            .any(|c| c.cause.as_deref() == Some(crate::data::DOMAINS_NOT_CAPTURED))
    });
    if uncaptured {
        out.push(Unevaluated {
            gate: GateId::Domains,
            mode: None,
            cause: crate::data::DOMAINS_NOT_CAPTURED.to_owned(),
            supply: SUPPLY_DOMAINS.to_owned(),
        });
    }
    let unfiltered: Vec<&str> = results
        .data
        .iter()
        .flat_map(|d| &d.sheets)
        .filter(|s| {
            s.domains
                .iter()
                .any(|c| c.cause.as_deref() == Some(crate::data::FILTERS_NOT_CAPTURED))
        })
        .map(|s| s.name.as_str())
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();
    if !unfiltered.is_empty() {
        out.push(Unevaluated {
            gate: GateId::Domains,
            mode: None,
            cause: crate::data::FILTERS_NOT_CAPTURED.to_owned(),
            supply: supply_filters(&unfiltered),
        });
    }
    out
}

/// What to supply for the controls of `worksheets` when the capture holds none of their filters.
pub(crate) fn supply_filters(worksheets: &[&str]) -> String {
    let named: Vec<String> = worksheets.iter().map(|w| format!("`{w}`")).collect();
    format!(
        "the filters of worksheet(s) {}: Tableau's API reads only the filters of the sheet a \
         scenario shows, and no scenario of the capture shows theirs; take the capture again with \
         a scenario that opens each one's dashboard (an `activateSheet` step): \
         `rayfin-migrate oracle capture <view-url> --scenarios <file> --out <id>.json`, \
         passed with --capture",
        named.join(", ")
    )
}

/// What to supply when the capture has scenarios and G3 judged none: each scenario's cause, and
/// a retaken capture for those whose capture reports no mark selected (the only cause a retake
/// can settle). A scenario repeated on several dashboards is listed once.
fn none_judged_supply(scenarios: &[rfm_ir::gates::G3Scenario]) -> String {
    let mut causes = BTreeMap::new();
    for s in scenarios {
        let cause = s
            .failure
            .as_deref()
            .or_else(|| s.sheets.iter().find_map(|w| w.values_reason.as_deref()))
            .unwrap_or("not evaluable on any sheet");
        causes.entry(s.scenario.as_str()).or_insert(cause);
    }
    let listed: Vec<String> = causes
        .iter()
        .map(|(id, cause)| format!("`{id}`: {cause}"))
        .collect();
    let retake: Vec<&str> = causes
        .iter()
        .filter(|(_, cause)| cause.contains(rfm_ir::oracle::NO_MARK_SELECTED))
        .map(|(id, _)| *id)
        .collect();
    let supply = format!(
        "scenarios G3 can judge: none of the capture's could be ({})",
        listed.join("; ")
    );
    if retake.is_empty() {
        return supply;
    }
    let retake: Vec<String> = retake.iter().map(|id| format!("`{id}`")).collect();
    format!(
        "{supply}; retake the capture of {} with `rayfin-migrate oracle capture <view-url> \
         --scenarios <file> --out <id>.json`, so that it records what each selection did",
        retake.join(", ")
    )
}

/// What to supply for G4c.
const SUPPLY_EVIDENCE: &str = "Tableau's rendered view: take it with `rayfin-migrate oracle \
     evidence <view-url> --out <id>.evidence.json` and pass it with --evidence, or put it beside \
     the capture <id>.json";

/// What to supply for G3.
const SUPPLY_SCENARIOS: &str = "a capture with scenarios that change the app's filters or \
     parameters: `rayfin-migrate oracle capture <view-url> --scenarios <file> --out <id>.json`, \
     passed with --capture";

/// What to supply for the domain gate.
pub(crate) const SUPPLY_DOMAINS: &str = "the capture holds no domains; take it again with them: \
     `rayfin-migrate oracle capture <view-url> --out <id>.json` (without --no-domains), passed with --capture; \
     in a batch, delete the workbook's capture (`captures/<id>.json` under the batch's --out, or \
     the manifest's `capture`) and run the batch again: it takes that capture again, with the \
     domains unless given --no-domains, and reuses the rendered view";

const OUTLINE_UNDECIDED: &str = "paintedOutlineUndecided";

pub(crate) fn missing_input(cause: &str) -> bool {
    !matches!(cause, COORDINATES_NOT_COMPARED | OUTLINE_UNDECIDED)
}

/// The gates a scorecard left unevaluated: its own list
/// from version 5; for an earlier scorecard, G4c in each mode whose card says it had no
/// readable rendered view (G3's cause was not recorded then).
#[must_use]
pub fn unevaluated_of(card: &RunScorecard) -> Vec<Unevaluated> {
    if card.version >= 5 {
        return card.unevaluated.clone();
    }
    card.gates
        .iter()
        .filter(|g| g.gate == GateId::G4c)
        .filter_map(|g| {
            let seen = &g.coverage.as_ref()?.not_evaluable;
            let cause = if seen.contains_key("evidenceAbsent") {
                "noEvidence"
            } else if seen.contains_key("evidenceFailed") {
                "evidenceUnreadable"
            } else {
                return None;
            };
            Some(Unevaluated {
                gate: g.gate,
                mode: g.mode,
                cause: cause.to_owned(),
                supply: SUPPLY_EVIDENCE.to_owned(),
            })
        })
        .collect()
}

/// The result of a scorecard by the rule for gates left unevaluated: a scorecard written before
/// version 5 that says passed (or passed with accepted deviations) but compared nothing with
/// Tableau's rendered view is passed, not fully evaluated.
#[must_use]
pub fn result_of(card: &RunScorecard) -> RunResult {
    match card.result {
        RunResult::Passed | RunResult::PassedWithAcceptedDeviations
            if !unevaluated_of(card).is_empty() =>
        {
            RunResult::PassedNotFullyEvaluated
        }
        result => result,
    }
}

/// The first line of the scorecard, its page, the portfolio and stderr for a run that was not
/// fully evaluated: the gates and what to do next.
#[must_use]
pub fn unevaluated_line(unevaluated: &[Unevaluated]) -> Option<String> {
    if unevaluated.is_empty() {
        return None;
    }
    let mut supplies: Vec<(bool, &str, Vec<String>)> = Vec::new();
    for u in unevaluated {
        let label = match u.mode {
            Some(mode) => format!("{} ({})", u.gate.label(), mode.as_str()),
            None => u.gate.label().to_owned(),
        };
        let is_input = missing_input(&u.cause);
        match supplies
            .iter_mut()
            .find(|(input, s, _)| *input == is_input && *s == u.supply)
        {
            Some((_, _, gates)) => gates.push(label),
            None => supplies.push((is_input, u.supply.as_str(), vec![label])),
        }
    }
    Some(format!(
        "not fully evaluated: {}",
        supplies
            .iter()
            .map(|(is_input, supply, gates)| {
                let action = if *is_input { "supply " } else { "" };
                format!("{} not evaluated; {action}{supply}", gates.join(", "))
            })
            .collect::<Vec<_>>()
            .join("; ")
    ))
}

/// Whether G1 compared no worksheet with Tableau (none passed or failed).
fn none_judged(data: &DataOutcome) -> bool {
    !data
        .sheets
        .iter()
        .any(|s| matches!(s.g1, Some(GateOutcome::Pass | GateOutcome::Fail)))
}

fn none_judged_message(data: &DataOutcome) -> String {
    let planned = data.sheets.iter().filter(|s| s.planned).count();
    format!(
        "G1 compared none of the {} visible worksheets with Tableau ({planned} planned): the run \
         shows no number equal to Tableau's",
        data.sheets.len()
    )
}

/// Every check that failed at a gate, by the identifier an accepted deviation names it with.
pub(crate) fn failed_checks(results: &Results) -> Vec<FailedCheck> {
    let mut out: Vec<FailedCheck> = Vec::new();
    let mut push = |gate: GateId, mode: Option<DataMode>, subject: &str, check: &str, message| {
        if let Some(found) = out
            .iter_mut()
            .find(|c| c.gate == gate && c.mode == mode && c.subject == subject && c.check == check)
        {
            found.message = format!("{}; {message}", found.message);
        } else {
            out.push(FailedCheck {
                gate,
                mode,
                subject: subject.to_owned(),
                check: check.to_owned(),
                message,
                accepted: None,
            });
        }
    };
    // A fixture-only run planned offline: G1 judged nothing because it did not run.
    if let Some(data) = results.data.as_ref().filter(|_| !results.fixture_only) {
        if none_judged(data) {
            push(
                GateId::G1,
                None,
                WORKBOOK_SUBJECT,
                NONE_JUDGED,
                none_judged_message(data),
            );
        }
        for sheet in data
            .sheets
            .iter()
            .filter(|s| s.g1 == Some(GateOutcome::Fail))
        {
            push(
                GateId::G1,
                None,
                &sheet.name,
                "values",
                sheet
                    .error
                    .clone()
                    .unwrap_or_else(|| "the query's result differs from Tableau's".into()),
            );
        }
        for sheet in &data.sheets {
            for control in sheet
                .domains
                .iter()
                .filter(|d| d.outcome == Some(GateOutcome::Fail))
            {
                push(
                    GateId::Domains,
                    None,
                    &sheet.name,
                    &format!("{DOMAIN_CHECK}{}", control.field),
                    domain_failure(control),
                );
            }
        }
    }
    if let Some(report) = &results.g2 {
        for (worksheet, message) in report.failures() {
            push(GateId::G2, None, worksheet, G2_FORMAT_CHECK, message);
        }
    }
    if let Some(report) = &results.g6 {
        for step in &report.steps {
            for threw in &step.threw {
                push(GateId::G6, None, "app", PAGE_THREW, threw.clone());
            }
        }
        for step in report
            .steps
            .iter()
            .filter(|s| s.outcome == GateOutcome::Fail)
        {
            let errors = step.errors.len();
            push(
                GateId::G6,
                None,
                "app",
                &variant(&step.step),
                format!(
                    "{} failed{}",
                    variant(&step.step),
                    if errors == 0 {
                        String::new()
                    } else {
                        format!(" with {errors} errors")
                    }
                ),
            );
        }
    }
    for mode in [DataMode::Fixture, DataMode::Live] {
        let reports = match mode {
            DataMode::Fixture => results.fixture.as_ref().map(|(a, b)| (a, b)),
            DataMode::Live => results.live.as_ref().map(|(a, b, _)| (a, b)),
        };
        let Some((a, b)) = reports else { continue };
        for dashboard in &b.dashboards {
            if let Some(threw) = &dashboard.threw {
                push(
                    GateId::G4b,
                    Some(mode),
                    &dashboard.dashboard,
                    PAGE_THREW,
                    threw.clone(),
                );
            }
            for line in &dashboard.console {
                push(
                    GateId::G4b,
                    Some(mode),
                    &dashboard.dashboard,
                    "console",
                    line.clone(),
                );
            }
            for zone in &dashboard.zones {
                let name = if zone.zone.is_empty() {
                    zone.zone_id.map(|id| format!("#{id}")).unwrap_or_default()
                } else {
                    zone.zone.clone()
                };
                let subject = format!("{}/{name}", dashboard.dashboard);
                for issue in &zone.issues {
                    push(
                        GateId::G4b,
                        Some(mode),
                        &subject,
                        &variant(&issue.kind),
                        issue.message.clone(),
                    );
                }
            }
        }
        for sheet in &a.worksheets {
            for d in &sheet.disagreements {
                let message = format!(
                    "{}Tableau: {}; rendered: {}",
                    d.channel
                        .as_deref()
                        .map(|c| format!("{c}: "))
                        .unwrap_or_default(),
                    d.tableau.as_deref().unwrap_or("-"),
                    d.rendered.as_deref().unwrap_or("-")
                );
                push(
                    GateId::G4a,
                    Some(mode),
                    &sheet.worksheet,
                    &variant(&d.kind),
                    message,
                );
            }
            for layer in sheet.data.iter().filter(|l| l.outcome == GateOutcome::Fail) {
                push(
                    GateId::G4a,
                    Some(mode),
                    &sheet.worksheet,
                    "data",
                    format!(
                        "layer {}: {} rows drawn for {} of Tableau's, {} missing, {} extra",
                        layer.layer,
                        layer.rendered,
                        layer.expected,
                        layer.missing.len(),
                        layer.extra.len()
                    ),
                );
            }
            if sheet.outcome == GateOutcome::Fail {
                for check in sheet
                    .painted_outlines
                    .iter()
                    .filter(|c| c.outcome == GateOutcome::Fail)
                {
                    push(
                        GateId::G4a,
                        Some(mode),
                        &sheet.worksheet,
                        "paintedOutline",
                        format!(
                            "layer {}{}: {}",
                            check.layer,
                            check
                                .dashboard
                                .as_ref()
                                .map_or_else(String::new, |name| format!(" on {name}")),
                            check.details.join("; ")
                        ),
                    );
                }
            }
        }
    }
    for (mode, report) in g4c_modes(results) {
        for dashboard in &report.dashboards {
            for zone in &dashboard.zones {
                let subject = format!("{}/{}", dashboard.dashboard, zone.zone);
                for check in zone
                    .checks
                    .iter()
                    .filter(|c| c.outcome == GateOutcome::Fail)
                {
                    let differences: Vec<String> = check
                        .differences
                        .iter()
                        .map(|d| {
                            format!(
                                "{} {}: {:?} in Tableau, {:?} in the app",
                                d.kind, d.at, d.expected, d.actual
                            )
                        })
                        .collect();
                    push(
                        GateId::G4c,
                        Some(mode),
                        &subject,
                        &variant(&check.check),
                        differences.join("; "),
                    );
                }
            }
        }
    }
    if let Some((_, _, report)) = &results.live {
        for query in report
            .queries
            .iter()
            .filter(|q| q.outcome == GateOutcome::Fail)
        {
            let fields: Vec<_> = query
                .fields
                .iter()
                .filter(|f| f.outcome == GateOutcome::Fail)
                .collect();
            if let Some(error) = &query.error {
                push(GateId::LiveData, None, &query.query, "error", error.clone());
            } else if fields.is_empty() {
                push(
                    GateId::LiveData,
                    None,
                    &query.query,
                    "rows",
                    format!("{} rows, {} expected", query.rows, query.expected_rows),
                );
            }
            for field in fields {
                push(
                    GateId::LiveData,
                    None,
                    &query.query,
                    &field.field,
                    field
                        .message
                        .clone()
                        .unwrap_or_else(|| format!("column {} differs", field.column)),
                );
            }
        }
    }
    if let Some(data) = &results.data {
        for (worksheet, check) in unserved(data) {
            push(
                GateId::Modules,
                None,
                &worksheet.name,
                &check.check,
                format!(
                    "the module does not serve this state; serving it needs {}",
                    check.constructs.join(", ")
                ),
            );
        }
    }
    if let Some(report) = &results.modules {
        for (query, message) in report.failures() {
            push(
                GateId::Modules,
                None,
                query,
                rfm_ir::gates::MODULE_CONFORMANCE_CHECK,
                message,
            );
        }
    }
    for report in [&results.g3_fixture, &results.g3_live]
        .into_iter()
        .flatten()
    {
        for (subject, check, message) in report.failures() {
            push(GateId::G3, Some(report.mode), &subject, check, message);
        }
    }
    if let Some(report) = &results.g5 {
        for check in report
            .checks
            .iter()
            .filter(|c| c.binds && c.outcome == GateOutcome::Fail)
        {
            push(
                GateId::G5,
                None,
                &check.dashboard,
                check.check.as_str(),
                check.message.clone(),
            );
        }
    }
    for check in &results.connector_failures {
        push(
            check.gate,
            check.mode,
            &check.subject,
            &check.check,
            check.message.clone(),
        );
    }
    out
}

/// Every unserved condition of the visible worksheets' query modules: a partial module is one
/// failed check per condition (`module:<case>`, subject the worksheet; `docs/interaction.md`).
fn unserved(
    data: &DataOutcome,
) -> impl Iterator<
    Item = (
        &rfm_ir::plan::WorksheetPlan,
        rfm_plan::template::UnservedCheck,
    ),
> {
    data.plan
        .worksheets
        .iter()
        .filter(|w| data.sheets.iter().any(|s| s.name == w.name))
        .flat_map(|w| {
            w.module
                .iter()
                .flat_map(rfm_plan::template::unserved_checks)
                .map(move |check| (w, check))
        })
}

fn layer_name(layer: LibraryLayer) -> &'static str {
    match layer {
        LibraryLayer::Composite => "composite",
        LibraryLayer::Grammar => "grammar",
        LibraryLayer::Placeholder => "placeholder",
    }
}

fn worksheets(
    results: &Results,
    placeholders: &mut BTreeMap<String, usize>,
    omissions: &mut BTreeMap<String, usize>,
) -> Vec<WorksheetScore> {
    let data_sheets = results
        .data
        .as_ref()
        .map(|d| d.sheets.as_slice())
        .unwrap_or_default();
    let mut names: Vec<String> = data_sheets.iter().map(|s| s.name.clone()).collect();
    if let Some(input) = &results.input {
        for sheet in &input.sheets {
            if !names.contains(&sheet.name) {
                names.push(sheet.name.clone());
            }
        }
    }
    let fixture_g4a = results.fixture.as_ref().map(|(a, _)| a);
    let live_g4a = results.live.as_ref().map(|(a, _, _)| a);
    let live_data = results.live.as_ref().map(|(_, _, d)| d);
    names
        .into_iter()
        .map(|name| {
            let data = data_sheets.iter().find(|s| s.name == name);
            let sheet = results
                .input
                .as_ref()
                .and_then(|i| i.sheets.iter().find(|s| s.name == name));
            let query = sheet.and_then(|sheet| {
                results
                    .input
                    .as_ref()?
                    .queries
                    .iter()
                    .find(|q| q.sheet == sheet.id)
            });
            let layer = results.layers.get(&name).map(|l| l.layer);
            let mut blockers: Vec<String> = data
                .map(|d| d.blockers.clone())
                .or_else(|| results.data_blockers.get(&name).cloned())
                .unwrap_or_default();
            if let Some(sheet) = sheet {
                let mut constructs: Vec<&str> = sheet
                    .blockers
                    .iter()
                    .map(|b| b.construct.as_str())
                    .collect();
                constructs.sort_unstable();
                constructs.dedup();
                if layer == Some(LibraryLayer::Placeholder) {
                    for construct in &constructs {
                        *placeholders.entry((*construct).to_owned()).or_default() += 1;
                    }
                }
                blockers.extend(constructs.iter().map(|c| format!("drawing: {c}")));
            }
            let has_dax = query.is_some_and(|q| q.dax.is_some());
            if sheet.is_some() && !has_dax {
                *placeholders.entry("query".to_owned()).or_default() += 1;
            }
            let mut left_out: Vec<String> = sheet
                .map(|s| {
                    s.omissions
                        .iter()
                        .map(|o| o.construct.as_str().to_owned())
                        .collect()
                })
                .unwrap_or_default();
            left_out.sort();
            left_out.dedup();
            for construct in &left_out {
                *omissions.entry(construct.clone()).or_default() += 1;
            }
            let marks = |report: Option<&G4aReport>| {
                report
                    .and_then(|r| r.worksheets.iter().find(|w| w.worksheet == name))
                    .map_or((None, Vec::new()), |w| {
                        (Some(w.outcome), w.painted_outlines.clone())
                    })
            };
            let (g4a_fixture, painted_outlines_fixture) = marks(fixture_g4a);
            let (g4a_live, painted_outlines_live) = marks(live_g4a);
            let live_query =
                query.and_then(|q| live_data?.queries.iter().find(|l| l.query == q.name));
            let planned_module = results.data.as_ref().and_then(|d| {
                d.plan
                    .worksheets
                    .iter()
                    .find(|w| w.name == name)?
                    .module
                    .as_ref()
            });
            let conformance = query.and_then(|q| {
                results
                    .modules
                    .as_ref()?
                    .modules
                    .iter()
                    .find(|m| m.query == q.name)
            });
            let g3 = |report: &Option<G3Report>| g3_of(report.as_ref()?, &name);
            WorksheetScore {
                worksheet: name.clone(),
                planned: data.map_or_else(|| results.data_planned.contains(&name), |d| d.planned),
                blockers,
                data_complete: results
                    .data
                    .as_ref()
                    .and_then(|d| d.plan.worksheets.iter().find(|w| w.name == name))
                    .and_then(|w| w.finishing.as_ref())
                    .map(|f| f.complete),
                warnings: data.map(|d| d.warnings.clone()).unwrap_or_default(),
                component: results
                    .layers
                    .get(&name)
                    .map(|l| l.component.clone())
                    .or_else(|| sheet.map(|s| s.component.clone())),
                layer: layer.map(|l| layer_name(l).to_owned()),
                query: query.map(|q| q.name.clone()),
                query_print: results.data.as_ref().and_then(|d| d.prints.query(&name)),
                dax: has_dax,
                rows: data.and_then(|d| d.rows),
                query_ms: data.and_then(|d| d.median_warm_ms),
                g1: data.and_then(|d| d.g1),
                g1_cause: data.and_then(|d| d.cause.clone()),
                g1_detail: data.and_then(|d| d.detail.clone()),
                fused_failure: data.and_then(|d| d.fused_failure.clone()),
                fused_detail: data.and_then(|d| d.fused_detail.clone()),
                g1_evidence: g1_evidence(data, results.g3_live.as_ref(), &name),
                reads_clock: reads_clock(results, &name),
                g4a_fixture,
                g4a_live,
                painted_outlines_fixture,
                painted_outlines_live,
                live_data: live_query.map(|l| l.outcome),
                live_mismatches: live_query
                    .map(|l| {
                        l.error
                            .iter()
                            .cloned()
                            .chain(
                                l.fields
                                    .iter()
                                    .filter(|f| f.outcome == GateOutcome::Fail)
                                    .map(|f| {
                                        format!(
                                            "field {} (column {}): {}",
                                            f.field,
                                            f.column,
                                            f.message.as_deref().unwrap_or("differs")
                                        )
                                    }),
                            )
                            .collect()
                    })
                    .unwrap_or_default(),
                module: planned_module.map(|m| m.status),
                unserved: planned_module
                    .map(|m| {
                        rfm_plan::template::unserved_checks(m)
                            .into_iter()
                            .map(|c| c.check)
                            .collect()
                    })
                    .unwrap_or_default(),
                unserved_causes: planned_module
                    .map(|m| unserved_causes(&rfm_plan::template::unserved_checks(m)))
                    .unwrap_or_default(),
                omissions: left_out,
                conformance: conformance.map(conformance_outcome),
                changed_by_hand: conformance.is_some_and(|m| m.changed_by_hand),
                g3_fixture: g3(&results.g3_fixture),
                g3_live: g3(&results.g3_live),
                tooltips: tooltips(results, &name),
                domains: data.and_then(|d| sheet_domains(&d.domains)),
            }
        })
        .collect()
}

/// A worksheet's filter controls by the domain gate, counted; `None` when it has none.
fn sheet_domains(controls: &[crate::data::DomainCheck]) -> Option<SheetDomains> {
    if controls.is_empty() {
        return None;
    }
    let mut summary = SheetDomains {
        outcome: GateOutcome::NotEvaluable,
        rules: BTreeMap::new(),
        not_judged: BTreeMap::new(),
        failures: Vec::new(),
        passed: Vec::new(),
    };
    for control in controls {
        match (control.rule, control.outcome) {
            (Some(rule), Some(outcome)) => {
                let counts = summary.rules.entry(rule.to_string()).or_default();
                match outcome {
                    GateOutcome::Pass => {
                        counts.pass += 1;
                        summary.passed.push(control.field.clone());
                    }
                    GateOutcome::Fail => {
                        counts.fail += 1;
                        summary.failures.push(format!(
                            "{}: {}",
                            control.field,
                            domain_failure(control)
                        ));
                    }
                    GateOutcome::NotEvaluable => counts.not_evaluable += 1,
                }
            }
            _ => {
                let cause = control
                    .cause
                    .clone()
                    .unwrap_or_else(|| crate::data::DOMAIN_NOT_EVALUABLE.to_owned());
                *summary.not_judged.entry(cause).or_default() += 1;
            }
        }
    }
    let counts = summary.counts();
    summary.outcome = if counts.fail > 0 {
        GateOutcome::Fail
    } else if counts.pass > 0 {
        GateOutcome::Pass
    } else {
        GateOutcome::NotEvaluable
    };
    Some(summary)
}

/// The view's zone id on the page the app draws for a worksheet published as a tab of its own
/// ([`rfm_ir::layout::PageKind::Worksheet`]: 1 the root, 2 the view).
const TAB_VIEW_ZONE: i64 = 2;

/// What Tableau's capture read on hover in its default scenario, by page and zone id: marks
/// hovered and distinct tooltips seen. A dashboard's zones keep their ids. A worksheet published as
/// a tab of its own (a sheet of type worksheet, not in a story) is read as the app's page for it:
/// its view (`viz`) pairs by role with the page's view, [`TAB_VIEW_ZONE`], as G4c pairs the zones
/// of a tab; sheet names are unique in a workbook, so a page's key cannot meet a dashboard's.
/// Empty when the bytes are not an evidence capture.
#[must_use]
pub fn tooltip_evidence(bytes: &[u8]) -> BTreeMap<(String, i64), (u32, u32)> {
    use rfm_ir::oracle::SheetType;
    let mut out = BTreeMap::new();
    let Ok(capture) = serde_json::from_slice::<rfm_ir::oracle::EvidenceCapture>(bytes) else {
        return out;
    };
    let Some(scenario) = capture.scenarios.first() else {
        return out;
    };
    for sheet in &scenario.sheets {
        if sheet.story_point.is_some() {
            continue;
        }
        let view = sheet.zones.iter().find(|z| z.kind == "viz").map(|z| z.id);
        let page_zone = |zone: i64| match sheet.sheet_type {
            SheetType::Dashboard => Some(zone),
            SheetType::Worksheet => (Some(zone) == view).then_some(TAB_VIEW_ZONE),
            SheetType::Story => None,
        };
        let zones = sheet.tooltips.as_ref().and_then(|t| t.captured());
        for zone in zones.into_iter().flatten() {
            let Some(id) = page_zone(zone.zone) else {
                continue;
            };
            let seen = u32::try_from(zone.samples.len()).unwrap_or(u32::MAX);
            out.insert((sheet.name.clone(), id), (zone.hovered, seen));
        }
    }
    out
}

/// A worksheet's tooltip line: G4c's tooltip comparison in every zone of the app's dashboards
/// that draws it, in each data mode G4c ran in. `None` when no zone draws it.
fn tooltips(results: &Results, name: &str) -> Option<SheetTooltips> {
    let input = results.input.as_ref()?;
    let module = input.sheets.iter().find(|s| s.name == name)?;
    let zones: Vec<(&DashboardModule, &ZoneModule)> = input
        .dashboards
        .iter()
        .flat_map(|d| d.zones.iter().map(move |z| (d, z)))
        .filter(|(_, z)| {
            matches!(&z.content, rfm_ir::app::ZoneRender::Sheet { sheet, .. } if *sheet == module.id)
        })
        .collect();
    let missing_plan = |kind, name| {
        tooltip_unscored(
            "noLayoutPlan",
            format!("{kind} {name:?} has no layout plan"),
            0,
        )
    };
    let planless_sheet = module.plan.is_none();
    if zones.is_empty() && !planless_sheet {
        return Some(SheetTooltips {
            line: TooltipsLine {
                status: TooltipsStatus::NotEvaluated,
                compared: 0,
                agreeing: 0,
                differing: 0,
                unpaired: 0,
                outside_window: 0,
                hovered: 0,
                reason: Some("notOnDashboard".to_owned()),
                detail: Some("no zone of the app's dashboards draws it".to_owned()),
            },
            zones: Vec::new(),
            fixture: None,
            live: None,
        });
    }
    // Every layer says it shows none: the workbook switches its tooltips off.
    let switched_off = module.plan.as_ref().is_some_and(|plan| {
        !plan.layers.is_empty()
            && plan
                .layers
                .iter()
                .all(|l| l.tooltip.as_ref().is_some_and(|t| !t.shown))
    });
    let line = |report: Option<&G4cReport>| {
        report.and_then(|report| {
            zones
                .iter()
                .map(|(dashboard, zone)| {
                    let planless = if planless_sheet {
                        Some(missing_plan("worksheet", name))
                    } else if dashboard.plan.is_none() {
                        Some(missing_plan("page", &dashboard.name))
                    } else {
                        None
                    };
                    zone_tooltips(
                        results,
                        report,
                        &dashboard.name,
                        zone,
                        switched_off,
                        planless,
                    )
                })
                .reduce(worse_sum)
                .or_else(|| planless_sheet.then(|| missing_plan("worksheet", name)))
        })
    };
    let fixture = line(results.fixture_g4c.as_ref());
    let live = line(results.live_g4c.as_ref());
    let line = match (&fixture, &live) {
        (Some(f), Some(l)) if tooltip_priority(f) > tooltip_priority(l) => f.clone(),
        (_, Some(l)) => l.clone(),
        (Some(f), None) => f.clone(),
        (None, None) if planless_sheet => missing_plan("worksheet", name),
        (None, None) if let Some((page, _)) = zones.iter().find(|(d, _)| d.plan.is_none()) => {
            missing_plan("page", &page.name)
        }
        (None, None) => TooltipsLine {
            status: TooltipsStatus::NotEvaluated,
            compared: 0,
            agreeing: 0,
            differing: 0,
            unpaired: 0,
            outside_window: 0,
            hovered: 0,
            reason: Some("notRun".to_owned()),
            detail: results
                .reasons
                .get(&(GateId::G4c, Some(DataMode::Live)))
                .or_else(|| results.reasons.get(&(GateId::G4c, Some(DataMode::Fixture))))
                .cloned()
                .or_else(|| Some("G4c did not run".to_owned())),
        },
    };
    Some(SheetTooltips {
        line,
        zones: zone_names(&zones),
        fixture,
        live,
    })
}

fn zone_names(zones: &[(&DashboardModule, &ZoneModule)]) -> Vec<String> {
    zones
        .iter()
        .map(|(d, z)| format!("{}/{}", d.name, z.dom_id))
        .collect()
}

fn tooltip_unscored(reason: &str, detail: String, hovered: u32) -> TooltipsLine {
    TooltipsLine {
        status: TooltipsStatus::NotEvaluated,
        compared: 0,
        agreeing: 0,
        differing: 0,
        unpaired: 0,
        outside_window: 0,
        hovered,
        reason: Some(reason.to_owned()),
        detail: Some(detail),
    }
}

/// Two lines of the same worksheet as one: the worse status, the counts summed.
fn worse_sum(a: TooltipsLine, b: TooltipsLine) -> TooltipsLine {
    let (mut out, other) = if tooltip_priority(&b) > tooltip_priority(&a) {
        (b, a)
    } else {
        (a, b)
    };
    out.compared += other.compared;
    out.agreeing += other.agreeing;
    out.differing += other.differing;
    out.unpaired += other.unpaired;
    out.outside_window += other.outside_window;
    out.hovered += other.hovered;
    out
}

/// On a status tie a reported failure or evidence gap takes precedence over a missing plan.
fn tooltip_priority(line: &TooltipsLine) -> (u8, bool) {
    (
        line.status.rank(),
        line.status == TooltipsStatus::NotEvaluated
            && line.reason.as_deref() != Some("noLayoutPlan"),
    )
}

/// One zone's tooltips in one G4c report.
fn zone_tooltips(
    results: &Results,
    report: &G4cReport,
    dashboard: &str,
    zone: &rfm_ir::app::ZoneModule,
    switched_off: bool,
    missing_plan: Option<TooltipsLine>,
) -> TooltipsLine {
    let evidence = zone
        .zone_id
        .and_then(|id| results.tooltip_evidence.get(&(dashboard.to_owned(), id)))
        .copied();
    let (hovered, seen) = evidence.unwrap_or_default();
    if let Some(line) = report
        .tooltips
        .iter()
        .find(|l| l.dashboard == dashboard && l.zone == zone.dom_id)
    {
        if let Some(missing) = &missing_plan
            && (line.status != TooltipStatus::NotEvaluated
                || matches!(line.reason, None | Some(TooltipReason::NoLayoutPlan)))
        {
            return missing.clone();
        }
        return TooltipsLine {
            status: match line.status {
                TooltipStatus::Agreeing => TooltipsStatus::Agreeing,
                TooltipStatus::Differing => TooltipsStatus::Differing,
                TooltipStatus::AppShowsNone => TooltipsStatus::AppShowsNone,
                TooltipStatus::SwitchedOff => TooltipsStatus::SwitchedOff,
                TooltipStatus::NotEvaluated => TooltipsStatus::NotEvaluated,
            },
            compared: line.compared,
            agreeing: line.agreeing,
            differing: line.differing,
            unpaired: line.unpaired,
            outside_window: line.unpaired_by.outside_window,
            hovered,
            reason: line.reason.map(|reason| {
                match reason {
                    TooltipReason::NoEvidence => "noEvidence",
                    TooltipReason::HoverMissed => "hoverMissed",
                    TooltipReason::NotDrawn => "notDrawn",
                    TooltipReason::Unpaired => "unpaired",
                    TooltipReason::NoRender => "noRender",
                    TooltipReason::NotSettled => "notSettled",
                    TooltipReason::NoLayoutPlan => "noLayoutPlan",
                }
                .to_owned()
            }),
            detail: line.detail.clone(),
        };
    }
    // Older reports have checks but no tooltip line.
    let not_evaluated = |reason: &str, detail: String| tooltip_unscored(reason, detail, hovered);
    let unmade = |why: &AppNotEvaluable| not_evaluated(tooltip_reason(why), why.message.clone());
    let Some(rd) = report.dashboards.iter().find(|d| d.dashboard == dashboard) else {
        return match &report.not_evaluable {
            Some(why) if missing_plan.is_none() || report.dashboards.is_empty() => unmade(why),
            _ => missing_plan.unwrap_or_else(|| {
                not_evaluated(
                    "noEvidence",
                    format!("G4c has no entry for dashboard {dashboard}"),
                )
            }),
        };
    };
    if let Some(why) = &rd.not_evaluable
        && (missing_plan.is_none() || rd.zones.is_empty())
    {
        return unmade(why);
    }
    let Some(rz) = rd.zones.iter().find(|z| z.zone == zone.dom_id) else {
        return missing_plan.unwrap_or_else(|| {
            not_evaluated(
                "noEvidence",
                format!("G4c made no check on zone {}", zone.dom_id),
            )
        });
    };
    let check = rz
        .checks
        .iter()
        .find(|c| c.check == rfm_ir::gates::EvidenceCheckKind::Tooltips);
    if let Some(missing) = missing_plan {
        return check
            .and_then(|check| check.not_evaluable.as_ref())
            .map_or(missing, unmade);
    }
    match check {
        Some(c) if c.outcome == GateOutcome::Fail => {
            let samples: BTreeSet<&str> = c
                .differences
                .iter()
                .filter_map(|d| sample_of(&d.at))
                .collect();
            let differing = u32::try_from(samples.len()).unwrap_or(u32::MAX);
            let compared = seen.max(differing);
            TooltipsLine {
                status: TooltipsStatus::Differing,
                compared,
                agreeing: compared - differing,
                differing,
                unpaired: 0,
                outside_window: 0,
                hovered,
                reason: None,
                detail: c
                    .differences
                    .first()
                    .map(|d| format!("{}: Tableau {:?}, app {:?}", d.at, d.expected, d.actual)),
            }
        }
        Some(c) => match &c.not_evaluable {
            Some(why) => unmade(why),
            None => not_evaluated("noEvidence", "G4c did not compare the tooltips".to_owned()),
        },
        // The check passed.
        None if seen > 0 => TooltipsLine {
            status: TooltipsStatus::Agreeing,
            compared: seen,
            agreeing: seen,
            differing: 0,
            unpaired: 0,
            outside_window: 0,
            hovered,
            reason: None,
            detail: None,
        },
        None if evidence.is_none() => not_evaluated(
            "noEvidence",
            format!(
                "the capture's hover counts for zone {} could not be read",
                zone.dom_id
            ),
        ),
        None if switched_off => TooltipsLine {
            status: TooltipsStatus::SwitchedOff,
            compared: 0,
            agreeing: 0,
            differing: 0,
            unpaired: 0,
            outside_window: 0,
            hovered,
            reason: None,
            detail: None,
        },
        None => not_evaluated(
            "hoverMissed",
            format!(
                "Tableau showed no tooltip on the {hovered} mark(s) hovered, though the \
                 workbook shows tooltips"
            ),
        ),
    }
}

/// The tooltip sample a G4c difference names (`zone 12 sample 3, line 2`: `3`).
fn sample_of(at: &str) -> Option<&str> {
    let rest = &at[at.find("sample ")? + "sample ".len()..];
    let end = rest
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(rest.len());
    (end > 0).then(|| &rest[..end])
}

/// A tooltip line's reason for an app item G4c could not evaluate.
fn tooltip_reason(why: &AppNotEvaluable) -> &'static str {
    use rfm_ir::gates::AppNotEvaluableReason as R;
    match why.reason {
        R::NoReference | R::ReferenceFailed | R::EvidenceMissing => "noEvidence",
        R::EvidenceInsufficient | R::LayerNullUnconfirmed => "hoverMissed",
        R::Unpaired => "unpaired",
        R::NotAChart | R::CustomShapesNotDrawn => "notDrawn",
        R::NoRender => "noRender",
        R::NotSettled => "notSettled",
        R::QueryFailed => "queryFailed",
        R::DataNotCaptured | R::ReferenceUndecided => "dataNotCaptured",
        R::Throttled => "throttled",
        R::Unanswered => "unanswered",
        R::NotPlanned => "notPlanned",
        R::NoLayoutPlan => "noLayoutPlan",
        R::Calibrating => "calibrating",
        R::GeneratedCoordinateNotCompared => "generatedCoordinateNotCompared",
        R::PaintedOutlineUndecided => "paintedOutlineUndecided",
    }
}

/// Whether a worksheet reads Tableau's clock: its plan reads a reading of it, a use of it blocks
/// the worksheet (the planner's `clock:<use>` blockers), or G1 is held on the clock's zone or
/// on a stale view.
fn reads_clock(results: &Results, name: &str) -> bool {
    let data = results.data.as_ref();
    let planned = data
        .and_then(|d| d.plan.worksheets.iter().find(|w| w.name == name))
        .is_some_and(|w| {
            w.parameters.iter().any(|p| p.parameter.kind() == "clock")
                || w.blockers.iter().any(|b| b.construct.starts_with("clock:"))
        });
    let sheet = data.and_then(|d| d.sheets.iter().find(|s| s.name == name));
    let blocked = sheet
        .map(|s| s.blockers.as_slice())
        .or_else(|| results.data_blockers.get(name).map(Vec::as_slice))
        .unwrap_or_default()
        .iter()
        .any(|line| {
            line.split_once(' ')
                .is_some_and(|(_, rest)| rest.starts_with("clock:"))
        });
    planned
        || blocked
        || matches!(
            sheet.and_then(|s| s.cause.as_deref()),
            Some("clockZoneUndecided" | "clockStale")
        )
}

/// Unserved checks by the construct serving them needs: each check once under each of its
/// constructs.
fn unserved_causes(checks: &[rfm_plan::template::UnservedCheck]) -> BTreeMap<String, Vec<String>> {
    let mut out: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for check in checks {
        let constructs: BTreeSet<&str> = check.constructs.iter().map(String::as_str).collect();
        for construct in constructs {
            out.entry(construct.to_owned())
                .or_default()
                .push(check.check.clone());
        }
    }
    out
}

/// What the app left unfinished, by construct: its placeholders and its omissions.
type Emitted<'a> = (&'a BTreeMap<String, usize>, &'a BTreeMap<String, usize>);

/// The worksheets the emitted app draws as tabs of their own.
fn tab_pages(input: Option<&AppInput>) -> Result<BTreeSet<String>, PageShapeError> {
    input
        .into_iter()
        .flat_map(|input| &input.dashboards)
        .try_fold(BTreeSet::new(), |mut tabs, page| {
            if page.page_spec()?.kind == rfm_ir::layout::PageKind::Worksheet {
                tabs.insert(page.name.clone());
            }
            Ok(tabs)
        })
}

/// Whether the workbook is wholly migrated: the app's worksheets against the worksheets the run
/// planned and the app it emitted (`None`: none), with the worksheets it draws as tabs (`pages`).
fn migrated(
    app: &[rfm_ir::reach::AppWorksheet],
    worksheets: &[WorksheetScore],
    emitted: Option<Emitted<'_>>,
    pages: &BTreeSet<String>,
) -> rfm_ir::reach::Migrated {
    let plan: BTreeMap<String, Vec<String>> = worksheets
        .iter()
        .map(|sheet| {
            let held: Vec<String> = if sheet.planned && sheet.dax {
                crate::portfolio::held(sheet)
                    .map(|held| held.split('+').map(str::to_owned).collect())
                    .unwrap_or_default()
            } else if sheet.planned {
                vec![rfm_ir::reach::NO_QUERY.to_owned()]
            } else {
                let data: Vec<String> = sheet
                    .blockers
                    .iter()
                    .filter_map(|b| crate::portfolio::construct_of(b))
                    .filter(|(lane, _)| *lane == "data")
                    .map(|(_, c)| c.to_owned())
                    .collect();
                if data.is_empty() {
                    vec![rfm_ir::reach::NOT_PLANNED.to_owned()]
                } else {
                    data
                }
            };
            (sheet.worksheet.clone(), held)
        })
        .collect();
    // A query module without DAX is the plan's to account for (`query` above), not the app's.
    let unfinished = emitted.map(|(placeholders, omissions)| {
        let mut out: BTreeMap<String, usize> = placeholders
            .iter()
            .filter(|(c, _)| c.as_str() != "query")
            .map(|(c, n)| (c.clone(), *n))
            .collect();
        for (c, n) in omissions {
            *out.entry(c.clone()).or_default() += n;
        }
        out
    });
    rfm_ir::reach::migrated(app.to_vec(), pages, &plan, unfinished.as_ref())
}

/// A module's conformance: fail when it cannot be run or differs, not evaluable when it was not
/// run (a placeholder's or a hidden sheet's module, whose states are counted and none checked),
/// pass when it answers as the plan's in every state.
fn conformance_outcome(module: &rfm_ir::gates::ModuleConformance) -> GateOutcome {
    if module.failure.is_some() {
        GateOutcome::Fail
    } else if module.not_run.is_some() || module.states == 0 {
        GateOutcome::NotEvaluable
    } else if module.agree < module.states {
        GateOutcome::Fail
    } else {
        GateOutcome::Pass
    }
}

/// A worksheet's G3 over every scenario: fail when any fails, pass when any passes, not
/// evaluable otherwise; `None` when no scenario has the worksheet.
fn g3_of(report: &G3Report, worksheet: &str) -> Option<GateOutcome> {
    let outcomes: Vec<GateOutcome> = report
        .scenarios
        .iter()
        .flat_map(|s| &s.sheets)
        .filter(|s| s.worksheet == worksheet)
        .map(|s| s.outcome)
        .collect();
    if outcomes.is_empty() {
        None
    } else if outcomes.contains(&GateOutcome::Fail) {
        Some(GateOutcome::Fail)
    } else if outcomes.contains(&GateOutcome::Pass) {
        Some(GateOutcome::Pass)
    } else {
        Some(GateOutcome::NotEvaluable)
    }
}

fn dashboards(
    results: &Results,
    placeholders: &mut BTreeMap<String, usize>,
    omissions: &mut BTreeMap<String, usize>,
) -> Vec<DashboardScore> {
    let Some(input) = &results.input else {
        return Vec::new();
    };
    let by_dashboard = |report: Option<&G4bReport>, name: &str| {
        report.and_then(|r| {
            r.dashboards
                .iter()
                .find(|d| d.dashboard == name)
                .map(|d| d.outcome)
        })
    };
    input
        .dashboards
        .iter()
        .map(|dashboard| {
            let mut zone_placeholders = Vec::new();
            for zone in &dashboard.zones {
                if let Some((construct, label)) = zone.content.unfinished() {
                    *placeholders
                        .entry(construct.as_str().to_owned())
                        .or_default() += 1;
                    zone_placeholders.push(label);
                }
            }
            for o in &dashboard.omissions {
                let construct = o.construct.as_str().to_owned();
                *omissions.entry(construct).or_default() += 1;
            }
            let details = dashboard.omissions.iter().map(|o| o.detail.clone());
            DashboardScore {
                dashboard: dashboard.name.clone(),
                zones: dashboard.zones.len(),
                placeholders: zone_placeholders,
                omissions: details.collect(),
                g4b_fixture: by_dashboard(
                    results.fixture.as_ref().map(|(_, b)| b),
                    &dashboard.name,
                ),
                g4b_live: by_dashboard(results.live.as_ref().map(|(_, b, _)| b), &dashboard.name),
                g4c_fixture: g4c_by_dashboard(results.fixture_g4c.as_ref(), &dashboard.name),
                g4c_live: g4c_by_dashboard(results.live_g4c.as_ref(), &dashboard.name),
                unchecked_zones: g4b_modes(results)
                    .filter_map(|(mode, report)| {
                        let d = report
                            .dashboards
                            .iter()
                            .find(|d| d.dashboard == dashboard.name)?;
                        (d.counts.unchecked > 0)
                            .then(|| (mode.as_str().to_owned(), d.counts.unchecked))
                    })
                    .collect(),
                header_issues: g4b_modes(results)
                    .filter_map(|(mode, report)| {
                        let d = report
                            .dashboards
                            .iter()
                            .find(|d| d.dashboard == dashboard.name)?;
                        let n = d
                            .zones
                            .iter()
                            .flat_map(|z| &z.issues)
                            .filter(|i| i.kind == G4bIssueKind::Headers)
                            .count();
                        (n > 0).then(|| (mode.as_str().to_owned(), n))
                    })
                    .collect(),
            }
        })
        .collect()
}

/// G4b's reports by data mode.
fn g4b_modes(results: &Results) -> impl Iterator<Item = (DataMode, &G4bReport)> {
    results
        .fixture
        .as_ref()
        .map(|(_, b)| (DataMode::Fixture, b))
        .into_iter()
        .chain(results.live.as_ref().map(|(_, b, _)| (DataMode::Live, b)))
}

/// The serialized name of a unit enum variant, such as `dataNotCaptured`.
pub(crate) fn variant<T: serde::Serialize>(value: &T) -> String {
    serde_json::to_value(value)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default()
}

fn count(map: &mut BTreeMap<String, usize>, key: String) {
    *map.entry(key).or_default() += 1;
}

fn not_evaluable(map: &mut BTreeMap<String, usize>, reason: Option<&AppNotEvaluable>) {
    if let Some(reason) = reason {
        count(map, variant(&reason.reason));
    }
}

/// What G4b checked: unchecked zones, checks not made by reason, issues by kind.
fn g4b_coverage(report: &G4bReport) -> Coverage {
    let mut coverage = Coverage {
        unchecked_zones: Some(
            report
                .dashboards
                .iter()
                .map(|d| d.counts.unchecked as usize)
                .sum(),
        ),
        ..Coverage::default()
    };
    not_evaluable(&mut coverage.not_evaluable, report.not_evaluable.as_ref());
    for dashboard in &report.dashboards {
        not_evaluable(
            &mut coverage.not_evaluable,
            dashboard.not_evaluable.as_ref(),
        );
        for zone in &dashboard.zones {
            for unchecked in &zone.unchecked {
                count(&mut coverage.not_evaluable, variant(&unchecked.reason));
            }
            for issue in &zone.issues {
                count(&mut coverage.issues, variant(&issue.kind));
            }
        }
    }
    coverage
}

/// What G4a checked: checks not made by reason (worksheets and layers' data), disagreements by
/// kind.
fn g4a_coverage(report: &G4aReport) -> Coverage {
    let mut coverage = Coverage::default();
    not_evaluable(&mut coverage.not_evaluable, report.not_evaluable.as_ref());
    for worksheet in &report.worksheets {
        not_evaluable(
            &mut coverage.not_evaluable,
            worksheet.not_evaluable.as_ref(),
        );
        for layer in &worksheet.data {
            not_evaluable(&mut coverage.not_evaluable, layer.not_evaluable.as_ref());
        }
        for disagreement in &worksheet.disagreements {
            count(&mut coverage.issues, variant(&disagreement.kind));
        }
    }
    coverage
}

/// What G4c compared: `evidenceAbsent` or `evidenceFailed` when the app was not compared with
/// Tableau's rendered view, checks not made by reason, failed checks by kind.
fn g4c_coverage(report: &G4cReport) -> Coverage {
    let mut coverage = Coverage::default();
    match report.evidence.status {
        EvidenceStatus::Absent => count(&mut coverage.not_evaluable, "evidenceAbsent".to_owned()),
        EvidenceStatus::Failed => count(&mut coverage.not_evaluable, "evidenceFailed".to_owned()),
        EvidenceStatus::Compared => {}
    }
    not_evaluable(&mut coverage.not_evaluable, report.not_evaluable.as_ref());
    for dashboard in &report.dashboards {
        not_evaluable(
            &mut coverage.not_evaluable,
            dashboard.not_evaluable.as_ref(),
        );
        for check in dashboard.zones.iter().flat_map(|z| &z.checks) {
            match check.outcome {
                GateOutcome::Fail => count(&mut coverage.issues, variant(&check.check)),
                GateOutcome::NotEvaluable => {
                    not_evaluable(&mut coverage.not_evaluable, check.not_evaluable.as_ref());
                }
                GateOutcome::Pass => {}
            }
        }
    }
    coverage
}

/// A dashboard's G4c outcome; when the gate could not compare the app at all (no rendered view),
/// that is every dashboard's outcome.
fn g4c_by_dashboard(report: Option<&G4cReport>, name: &str) -> Option<GateOutcome> {
    let report = report?;
    report
        .dashboards
        .iter()
        .find(|d| d.dashboard == name)
        .map(|d| d.outcome)
        .or((report.outcome == GateOutcome::NotEvaluable).then_some(GateOutcome::NotEvaluable))
}

/// G4c's reports by data mode.
fn g4c_modes(results: &Results) -> impl Iterator<Item = (DataMode, &G4cReport)> {
    results
        .fixture_g4c
        .as_ref()
        .map(|c| (DataMode::Fixture, c))
        .into_iter()
        .chain(results.live_g4c.as_ref().map(|c| (DataMode::Live, c)))
}

/// What the live-data check compared: queries not compared by reason, and fields not compared.
fn live_coverage(report: &LiveDataReport) -> Coverage {
    let mut coverage = Coverage::default();
    not_evaluable(&mut coverage.not_evaluable, report.not_evaluable.as_ref());
    for query in &report.queries {
        not_evaluable(&mut coverage.not_evaluable, query.not_evaluable.as_ref());
        let fields = query
            .fields
            .iter()
            .filter(|f| f.outcome == GateOutcome::NotEvaluable)
            .count();
        if fields > 0 {
            *coverage
                .not_evaluable
                .entry("fieldNotCompared".to_owned())
                .or_default() += fields;
        }
    }
    coverage
}

fn tally<T>(items: &[T], pass: impl Fn(&T) -> bool) -> Option<Tally> {
    (!items.is_empty()).then(|| Tally {
        pass: items.iter().filter(|i| pass(i)).count(),
        of: items.len(),
    })
}

fn card(gate: GateId, mode: Option<DataMode>, results: &Results) -> GateCard {
    GateCard {
        gate,
        mode,
        outcome: None,
        reason: results.reasons.get(&(gate, mode)).cloned(),
        passing: None,
        accepted: None,
        report: None,
        coverage: None,
    }
}

fn gates(results: &Results) -> Vec<GateCard> {
    let mut cards = Vec::new();

    let mut g0 = card(GateId::G0, None, results);
    g0.outcome = results.data.as_ref().and_then(|d| d.g0).or(results.g0);
    if g0.outcome.is_some() {
        g0.report = results
            .data_artifacts
            .get("data.g0")
            .or_else(|| results.data_artifacts.get("data.stage"))
            .cloned();
    }
    cards.push(g0);

    let mut g1 = card(GateId::G1, None, results);
    if let Some(data) = results.data.as_ref().filter(|_| !results.fixture_only) {
        let sheets = &data.sheets;
        g1.passing = tally(sheets, |s| s.g1 == Some(GateOutcome::Pass));
        g1.outcome = Some(if sheets.iter().any(|s| s.g1 == Some(GateOutcome::Fail)) {
            GateOutcome::Fail
        } else if !sheets.is_empty() && sheets.iter().all(|s| s.g1 == Some(GateOutcome::Pass)) {
            GateOutcome::Pass
        } else if none_judged(data) {
            // Nothing was compared with Tableau: the run proves no number, so it does not pass.
            GateOutcome::Fail
        } else {
            GateOutcome::NotEvaluable
        });
        if none_judged(data) {
            g1.reason = Some(none_judged_message(data));
        } else if g1.outcome == Some(GateOutcome::NotEvaluable) && g1.reason.is_none() {
            g1.reason =
                Some("not every worksheet has a query whose result could be compared".into());
        }
        g1.report = results.data_artifacts.get("data.g1").cloned();
    }
    cards.push(g1);
    cards.push(domains_card(results));

    let mut g2 = card(GateId::G2, None, results);
    if let Some(report) = &results.g2 {
        g2.outcome = Some(report.outcome);
        g2.passing = tally(&report.worksheets, G2Worksheet::passes);
        g2.report = Some("reports/g2.json".into());
        if let Some(n) = &report.not_evaluable {
            g2.reason = Some(n.message.clone());
        }
    }
    cards.push(g2);

    let mut g6 = card(GateId::G6, None, results);
    if let Some(report) = &results.g6 {
        g6.outcome = Some(report.outcome);
        g6.passing = tally(&report.steps, |s| s.outcome == GateOutcome::Pass);
        g6.report = Some("reports/g6.json".into());
        if report.outcome == GateOutcome::NotEvaluable {
            g6.reason = report
                .steps
                .iter()
                .find_map(|s| s.not_evaluable.as_ref())
                .map(|n| format!("{}: {}", variant(&n.reason), n.message));
        }
    }
    cards.push(g6);

    cards.push(modules_card(results));
    for mode in [DataMode::Fixture, DataMode::Live] {
        let reports = match mode {
            DataMode::Fixture => results.fixture.as_ref().map(|(a, b)| (a, b)),
            DataMode::Live => results.live.as_ref().map(|(a, b, _)| (a, b)),
        };
        let mut g4b = card(GateId::G4b, Some(mode), results);
        let mut g4a = card(GateId::G4a, Some(mode), results);
        if let Some((a, b)) = reports {
            g4b.outcome = Some(b.outcome);
            g4b.passing = tally(&b.dashboards, |d| d.outcome == GateOutcome::Pass);
            g4b.report = Some(format!("reports/g4b.{}.json", mode.as_str()));
            if let Some(n) = &b.not_evaluable {
                g4b.reason = Some(n.message.clone());
            }
            g4b.coverage = Some(g4b_coverage(b));
            g4a.outcome = Some(a.outcome);
            g4a.passing = tally(&a.worksheets, |w| w.outcome == GateOutcome::Pass);
            g4a.report = Some(format!("reports/g4a.{}.json", mode.as_str()));
            if let Some(n) = &a.not_evaluable {
                g4a.reason = Some(n.message.clone());
            }
            if mode == DataMode::Live {
                append_coordinate_details(&mut g4a, results);
            }
            g4a.coverage = Some(g4a_coverage(a));
        }
        cards.push(g4b);
        cards.push(g4a);
        let mut g4c = card(GateId::G4c, Some(mode), results);
        let report = match mode {
            DataMode::Fixture => results.fixture_g4c.as_ref(),
            DataMode::Live => results.live_g4c.as_ref(),
        };
        if let Some(c) = report {
            let zones: Vec<_> = c.dashboards.iter().flat_map(|d| &d.zones).collect();
            g4c.outcome = Some(c.outcome);
            g4c.passing = tally(&zones, |z| z.outcome == GateOutcome::Pass);
            g4c.report = Some(format!("reports/g4c.{}.json", mode.as_str()));
            if let Some(n) = &c.not_evaluable {
                g4c.reason = Some(n.message.clone());
            }
            g4c.coverage = Some(g4c_coverage(c));
        }
        cards.push(g4c);
    }

    let mut live = card(GateId::LiveData, Some(DataMode::Live), results);
    if let Some((_, _, report)) = &results.live {
        live.outcome = Some(report.outcome);
        live.passing = tally(&report.queries, |q| q.outcome == GateOutcome::Pass);
        live.report = Some("reports/live-data.json".into());
        if let Some(n) = &report.not_evaluable {
            live.reason = Some(n.message.clone());
        }
        append_coordinate_details(&mut live, results);
        live.coverage = Some(live_coverage(report));
    }
    cards.push(live);

    for (mode, report) in [
        (DataMode::Fixture, &results.g3_fixture),
        (DataMode::Live, &results.g3_live),
    ] {
        let mut g3 = card(GateId::G3, Some(mode), results);
        if let Some(report) = report {
            g3.outcome = Some(report.outcome);
            let sheets: Vec<_> = report
                .scenarios
                .iter()
                .flat_map(|s| &s.sheets)
                .filter(|s| s.outcome != GateOutcome::NotEvaluable)
                .collect();
            g3.passing = tally(&sheets, |s| s.outcome == GateOutcome::Pass);
            g3.report = Some(format!("reports/g3.{}.json", mode.as_str()));
            if let Some(n) = &report.not_evaluable {
                g3.reason = Some(n.message.clone());
            }
            g3.coverage = Some(g3_coverage(report));
        }
        cards.push(g3);
    }

    let mut g5 = card(GateId::G5, Some(DataMode::Live), results);
    if let Some(report) = &results.g5 {
        g5.outcome = Some(report.outcome);
        // Dashboards whose numbers, taken as final, would pass.
        g5.passing = tally(&report.dashboards, |d| {
            d.indicative == Some(GateOutcome::Pass)
        });
        g5.report = Some(
            results
                .g5_report
                .clone()
                .unwrap_or_else(|| "reports/g5.json".into()),
        );
        let failing: Vec<String> = report
            .checks
            .iter()
            .filter(|c| c.binds && c.outcome == GateOutcome::Fail)
            .map(|c| format!("{} {}: {}", c.dashboard, c.check.as_str(), c.message))
            .collect();
        if !failing.is_empty() {
            g5.reason = Some(failing.join("; "));
        } else if !report.limits.is_empty() {
            g5.reason = Some(
                report
                    .limits
                    .iter()
                    .map(|l| l.message.clone())
                    .collect::<Vec<_>>()
                    .join("; "),
            );
        }
    }
    cards.push(g5);

    let connector = results.deploy.as_ref().map_or_else(
        || card(GateId::Connector, None, results),
        |d| d.connector.clone(),
    );
    cards.push(connector);
    cards
}

/// The domain gate: each filter control of the worksheets the data path ran, the values its
/// domain query lists against Tableau's. Fail when a control fails, pass when one passes and none
/// fails, not evaluable when there are controls and none passed or failed; not run without a
/// control. It counts filter controls (not worksheets): those that passed of those that passed
/// or failed, with the others by cause in its coverage. It judges the query's values; what the
/// app's control draws is G4c's (`controlMembers`, `controlValue`), so one wrong domain can fail
/// both.
fn domains_card(results: &Results) -> GateCard {
    let mut gate = card(GateId::Domains, None, results);
    let Some(data) = &results.data else {
        gate.reason
            .get_or_insert_with(|| "no data plan: the data path did not complete".into());
        return gate;
    };
    let controls: Vec<&crate::data::DomainCheck> =
        data.sheets.iter().flat_map(|s| &s.domains).collect();
    if controls.is_empty() {
        gate.reason
            .get_or_insert_with(|| "no worksheet the data path ran has a filter control".into());
        return gate;
    }
    let judged = |c: &crate::data::DomainCheck| {
        matches!(c.outcome, Some(GateOutcome::Pass | GateOutcome::Fail))
    };
    let compared: Vec<_> = controls.iter().filter(|c| judged(c)).collect();
    gate.outcome = Some(
        if compared
            .iter()
            .any(|c| c.outcome == Some(GateOutcome::Fail))
        {
            GateOutcome::Fail
        } else if compared.is_empty() {
            GateOutcome::NotEvaluable
        } else {
            GateOutcome::Pass
        },
    );
    gate.passing = tally(&compared, |c| c.outcome == Some(GateOutcome::Pass));
    let mut coverage = Coverage::default();
    for control in controls.iter().filter(|c| !judged(c)) {
        let cause = control
            .cause
            .clone()
            .unwrap_or_else(|| crate::data::DOMAIN_NOT_EVALUABLE.into());
        count(&mut coverage.not_evaluable, cause);
    }
    let uncaptured = controls
        .iter()
        .filter(|c| c.cause.as_deref() == Some(crate::data::DOMAINS_NOT_CAPTURED))
        .count();
    let unfiltered = controls
        .iter()
        .filter(|c| c.cause.as_deref() == Some(crate::data::FILTERS_NOT_CAPTURED))
        .count();
    if gate.outcome == Some(GateOutcome::NotEvaluable) && gate.reason.is_none() {
        gate.reason = Some(format!(
            "none of the {} filter control(s) could be compared with Tableau's",
            controls.len()
        ));
    }
    if uncaptured > 0 && gate.outcome != Some(GateOutcome::Fail) {
        let why = format!(
            "{uncaptured} filter control(s) not compared: the capture holds no domains (taken \
             with --no-domains, or before domains were read by default)"
        );
        gate.reason = Some(match gate.reason.take() {
            Some(reason) => format!("{reason}; {why}"),
            None => why,
        });
    }
    if unfiltered > 0 && gate.outcome != Some(GateOutcome::Fail) {
        let why = format!(
            "{unfiltered} filter control(s) not compared: the capture holds no filters of their \
             worksheet (no scenario shows its sheet)"
        );
        gate.reason = Some(match gate.reason.take() {
            Some(reason) => format!("{reason}; {why}"),
            None => why,
        });
    }
    if gate.outcome == Some(GateOutcome::Fail) {
        let failing = data.sheets.iter().flat_map(|s| {
            s.domains
                .iter()
                .filter(|c| c.outcome == Some(GateOutcome::Fail))
                .map(move |c| format!("worksheet {} {}: {}", s.name, c.field, domain_failure(c)))
        });
        gate.reason = Some(failing.collect::<Vec<_>>().join("; "));
    }
    gate.coverage = Some(coverage);
    gate.report = results.data_artifacts.get("data.domains").cloned();
    gate
}

/// The modules gate: a partial module fails it (one failed check per unserved condition), and so
/// does an app's module that answers other than the plan's in a conformance state; otherwise its
/// outcome is conformance's. It counts the visible worksheets whose module is complete and
/// conforms.
fn modules_card(results: &Results) -> GateCard {
    let mut gate = card(GateId::Modules, None, results);
    let Some(data) = &results.data else {
        return gate;
    };
    let partial = unserved(data).next().is_some();
    let conformance = results.modules.as_ref();
    gate.outcome = Some(
        if partial || conformance.is_some_and(|r| r.outcome == GateOutcome::Fail) {
            GateOutcome::Fail
        } else {
            conformance.map_or(GateOutcome::NotEvaluable, |r| r.outcome)
        },
    );
    if let Some(report) = conformance {
        gate.report = Some(MODULES_REPORT_FILE.to_owned());
        if !partial && let Some(n) = &report.not_evaluable {
            gate.reason = Some(n.message.clone());
        }
        let mut coverage = Coverage {
            states: Some(Tally {
                pass: report.agree,
                of: report.states,
            }),
            ..Coverage::default()
        };
        for (kind, n) in [("notRun", report.not_run), ("leftOut", report.left_out)] {
            if n > 0 {
                coverage.not_evaluable.insert(kind.to_owned(), n);
            }
        }
        gate.coverage = Some(coverage);
    }
    let modules: Vec<_> = data
        .plan
        .worksheets
        .iter()
        .filter(|w| data.sheets.iter().any(|s| s.name == w.name))
        .filter_map(|w| w.module.as_ref().map(|m| (w, m)))
        .collect();
    gate.passing = tally(&modules, |(w, m)| {
        rfm_plan::template::unserved_checks(m).is_empty()
            && conformance.is_none_or(|r| {
                r.modules
                    .iter()
                    .filter(|c| c.worksheet == w.name)
                    .all(|c| conformance_outcome(c) != GateOutcome::Fail)
            })
    });
    gate
}

/// The strength of a worksheet's G1 pass: the strongest of the saved state's and of each live G3
/// scenario in which G1 found the rows the app drew right. None unless G1 passed at the saved
/// state with its strength recorded.
fn g1_evidence(
    data: Option<&crate::data::DataSheet>,
    g3_live: Option<&G3Report>,
    name: &str,
) -> Option<Evidence> {
    let saved = data.filter(|d| d.g1 == Some(GateOutcome::Pass))?.evidence?;
    Some(
        g3_live
            .into_iter()
            .flat_map(|r| &r.scenarios)
            .flat_map(|s| &s.sheets)
            .filter(|s| s.worksheet == name && s.values == Some(GateOutcome::Pass))
            .filter_map(|s| s.values_evidence)
            .fold(saved, Evidence::strongest),
    )
}

/// What G3 drove: the scenarios on each dashboard, the scenarios that leave every input at its
/// saved state (nothing to drive), captured scenarios that are not scenarios (a refused step, by
/// cause), scenarios whose state is not known, sheets whose rows G1 could not judge, and the
/// failed checks by kind.
fn g3_coverage(report: &G3Report) -> Coverage {
    let mut coverage = Coverage::default();
    let driven: Vec<_> = report
        .scenarios
        .iter()
        .filter(|s| s.outcome != GateOutcome::NotEvaluable)
        .collect();
    coverage.scenarios = tally(&driven, |s| s.outcome == GateOutcome::Pass);
    let mut not = |kind: &str, n: usize| {
        if n > 0 {
            *coverage.not_evaluable.entry(kind.to_owned()).or_default() += n;
        }
    };
    not("atSavedState", report.at_saved_state.len());
    for refused in &report.not_scenarios {
        not(&format!("notAScenario:{}", refused.cause.as_str()), 1);
    }
    not("scenarioNotKnown", report.scenarios.len() - driven.len());
    not(
        "valuesNotJudged",
        report
            .scenarios
            .iter()
            .flat_map(|s| &s.sheets)
            .filter(|s| s.values == Some(GateOutcome::NotEvaluable))
            .count(),
    );
    for (_, check, _) in report.failures() {
        *coverage.issues.entry(check.to_owned()).or_default() += 1;
    }
    coverage
}

/// The modules gate's report, relative to the run's output.
const MODULES_REPORT_FILE: &str = "reports/modules.json";

fn path_name(path: RequestPath) -> String {
    serde_json::to_value(path)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default()
}

fn speed_dashboards(report: &G5Report) -> Vec<SpeedDashboard> {
    report
        .dashboards
        .iter()
        .map(|d| SpeedDashboard {
            dashboard: d.dashboard.clone(),
            runs: d.warm.samples_ms.len().max(d.cold.samples_ms.len()),
            cold_median_ms: d.cold.median_ms,
            warm_median_ms: d.warm.median_ms,
            warm_max_ms: d.warm.max_ms,
            tableau_ms: d.tableau.as_ref().map(|t| t.median_ms),
            tableau_warm_ms: d
                .tableau
                .as_ref()
                .and_then(|t| t.warm.as_ref())
                .and_then(|w| w.median_ms),
            cold: (!d.cold.samples_ms.is_empty()).then(|| SpeedTail::from(&d.cold)),
            warm: (!d.warm.samples_ms.is_empty()).then(|| SpeedTail::from(&d.warm)),
            tableau_cold: d
                .tableau
                .as_ref()
                .and_then(|t| t.cold.as_ref())
                .map(SpeedTail::from),
            tableau_warm: d
                .tableau
                .as_ref()
                .and_then(|t| t.warm.as_ref())
                .map(SpeedTail::from),
        })
        .collect()
}

fn speed(report: &G5Report, paths: &[(String, G5Report)]) -> SpeedSummary {
    SpeedSummary {
        path: path_name(report.path),
        limits: report.limits.iter().map(|l| l.message.clone()).collect(),
        indicative: report.indicative,
        dashboards: speed_dashboards(report),
        floor_ms: report.floor.as_ref().and_then(|f| f.median_ms),
        queries: report
            .queries
            .iter()
            .map(|q| SpeedQuery {
                query: q.query.clone(),
                median_ms: q.runs.median_ms,
                above_floor_ms: q.above_floor_ms,
            })
            .collect(),
        separate: report
            .separate
            .iter()
            .map(|s| SpeedSeparate {
                what: s.what.clone(),
                median_ms: s.runs.median_ms,
                note: s.note.clone(),
            })
            .collect(),
        idle: report.idle.clone(),
        throttled: report.throttled.clone(),
        paths: paths
            .iter()
            .map(|(file, r)| SpeedPath {
                path: path_name(r.path),
                report: file.clone(),
                outcome: r.outcome,
                indicative: r.indicative,
                floor_ms: r.floor.as_ref().and_then(|f| f.median_ms),
                dashboards: speed_dashboards(r),
                idle: r.idle.clone(),
            })
            .collect(),
    }
}

/// The first of a fixture-only run's failures: such a run is never passed, whatever its fixture
/// gates say.
pub const FIXTURE_ONLY_FAILURE: &str = "fixture-only run: G1 (the value gate), the domains and \
     the live gates were not run, so nothing is judged passed";

fn failures(card: &RunScorecard, results: &Results) -> Vec<String> {
    let mut out = Vec::new();
    if results.data.is_none() {
        out.push("the data path did not complete".to_owned());
    }
    if results.input.is_none() {
        out.push("no app was generated".to_owned());
    }
    let mut rest = card_failures(card);
    let thrown = rest.iter().take_while(|l| l.contains(THREW)).count();
    out.splice(0..0, rest.drain(..thrown));
    out.extend(rest);
    if results.fixture_only {
        out.insert(0, FIXTURE_ONLY_FAILURE.to_owned());
    }
    unevaluated(out, card, results.previous.as_ref())
}

/// What a line of the run's failures says of a dashboard whose page threw on load.
const THREW: &str = ": the page threw on load in ";

/// The pages that threw on load (`pageThrew`: G4b's per dashboard and mode, G6's in the app's
/// tests), first among a run's failures: what the gates count after it (zones missing, charts not
/// rendered, tests failing) follows from it.
fn thrown(card: &RunScorecard) -> impl Iterator<Item = String> + '_ {
    card.failed_checks
        .iter()
        .filter(|c| matches!(c.gate, GateId::G4b | GateId::G6) && c.check == PAGE_THREW)
        .map(|c| match c.mode {
            Some(mode) => format!(
                "dashboard {}{THREW}{} mode: {}",
                c.subject,
                variant(&mode),
                c.message
            ),
            None => format!("{}{THREW}its tests: {}", c.subject, c.message),
        })
}

/// A run that nothing else fails still fails when it left a gate a pass requires unevaluated:
/// the one rule of the catalog's verdict (`notFullyEvaluated`); or a worksheet's tooltips
/// uncompared, which no gate fails (G4c passes a zone whose capture hovered nothing). Tooltips
/// uncompared because the run had no rendered view of Tableau are not a failure: the card lists
/// G4c as left unevaluated, and the result says so.
fn unevaluated(
    out: Vec<String>,
    card: &RunScorecard,
    previous: Option<&rfm_ir::catalog::CatalogEntry>,
) -> Vec<String> {
    if !out.is_empty() {
        return out;
    }
    let mut out = crate::catalog::not_evaluated_failures(card, previous);
    let no_evidence = card.unevaluated.iter().any(|u| u.gate == GateId::G4c);
    for sheet in &card.worksheets {
        if let Some(t) = &sheet.tooltips
            && t.line.status == TooltipsStatus::NotEvaluated
            && !(no_evidence && t.line.reason.as_deref() == Some("noEvidence"))
        {
            out.push(format!(
                "worksheet {}: its tooltips were not evaluated ({}): a pass requires them \
                 compared and agreeing",
                sheet.worksheet,
                t.line.reason.as_deref().unwrap_or("notEvaluated")
            ));
        }
    }
    out
}

/// The failures the card itself shows, a page that threw on load first; a gate's failure is left
/// out when a person accepted each of its failed checks. Nothing else can be accepted.
fn card_failures(card: &RunScorecard) -> Vec<String> {
    let mut out: Vec<String> = thrown(card).collect();
    for sheet in &card.worksheets {
        let name = &sheet.worksheet;
        if !sheet.planned {
            out.push(format!("worksheet {name}: no query is planned"));
        }
        if !sheet.dax {
            out.push(format!(
                "worksheet {name}: its query module has no generated DAX"
            ));
        }
        if sheet.layer.as_deref() == Some("placeholder") {
            out.push(format!("worksheet {name}: drawn as a placeholder"));
        }
        if !sheet.omissions.is_empty() {
            out.push(format!(
                "worksheet {name}: drawn without its {}",
                sheet.omissions.join(", ")
            ));
        }
    }
    for dashboard in &card.dashboards {
        for label in &dashboard.placeholders {
            out.push(format!(
                "dashboard {}: zone {label} is a placeholder",
                dashboard.dashboard
            ));
        }
        for detail in &dashboard.omissions {
            out.push(format!("dashboard {}: {detail}", dashboard.dashboard));
        }
    }
    for step in &card.steps {
        if step.status == StepStatus::Failed {
            out.push(format!(
                "step {} failed{}",
                step.step,
                step.detail
                    .as_deref()
                    .map(|d| format!(": {d}"))
                    .unwrap_or_default()
            ));
        }
    }
    for gate in &card.gates {
        if gate.outcome != Some(GateOutcome::Fail) {
            continue;
        }
        // A gate's failure is accepted only when it has failed checks and every one of them is.
        let open: Vec<String> = card
            .failed_checks
            .iter()
            .filter(|c| {
                c.accepted.is_none()
                    && c.gate == gate.gate
                    && (c.mode.is_none() || c.mode == gate.mode)
            })
            .map(|c| format!("{} {}", c.subject, c.check))
            .collect();
        match gate.accepted {
            Some(tally) if tally.pass == tally.of => {}
            Some(_) => out.push(format!("{} fails: {}", gate_name(gate), open.join(", "))),
            None => out.push(format!("{} fails", gate_name(gate))),
        }
    }
    if let Some(file) = &card.accepted_deviations {
        if let Some(error) = &file.error {
            out.push(format!("the accepted deviations cannot be read: {error}"));
        }
        for e in &file.stale {
            out.push(format!(
                "a stale accepted deviation in {}: {} passed in this run; a person must remove \
                 the entry",
                file.file,
                entry_name(e)
            ));
        }
    }
    if let Some(fleet) = &card.fleet {
        for (check, outcome) in &fleet.checks {
            if *outcome == GateOutcome::Fail {
                out.push(format!("the fleet's {check} fails in the checkout"));
            }
        }
        // The landed app must build; its charts may differ from Tableau on purpose.
        if let Some(landed) = &fleet.landed
            && landed
                .gates
                .iter()
                .any(|g| g.gate == GateId::G6 && g.outcome == Some(GateOutcome::Fail))
        {
            out.push("G6 fails on the app as it lands, with its hand edits".to_owned());
        }
    }
    out
}

/// A gate's name with its mode, for example `G4a (live)`.
pub fn gate_name(gate: &GateCard) -> String {
    match gate.mode {
        Some(mode)
            if matches!(
                gate.gate,
                GateId::G4a | GateId::G4b | GateId::G4c | GateId::G3
            ) =>
        {
            format!("{} ({})", gate.gate.label(), mode.as_str())
        }
        _ => gate.gate.label().to_owned(),
    }
}

/// The gates that did not count as passes, with the reason: not run or not evaluable.
pub fn not_counted(card: &RunScorecard) -> Vec<(String, String)> {
    card.gates
        .iter()
        .filter(|g| g.outcome != Some(GateOutcome::Pass) && g.outcome != Some(GateOutcome::Fail))
        .map(|g| {
            let state = if g.outcome.is_some() {
                "not evaluable"
            } else {
                "not run"
            };
            (
                gate_name(g),
                format!(
                    "{state}: {}",
                    g.reason.as_deref().unwrap_or("no reason recorded")
                ),
            )
        })
        .collect()
}

fn outcome(outcome: Option<GateOutcome>) -> &'static str {
    outcome.map_or("not run", GateOutcome::as_str)
}

/// The run's verdict in words: `pass`, `passed with accepted deviations`, `passed, not fully
/// evaluated`, `not fully compared` or `not passing`.
pub fn verdict(card: &RunScorecard) -> &'static str {
    match card.result {
        RunResult::Passed => "pass",
        RunResult::PassedWithAcceptedDeviations => "passed with accepted deviations",
        RunResult::PassedNotFullyEvaluated => "passed, not fully evaluated",
        RunResult::NotFullyCompared => "not fully compared",
        RunResult::Failed => "not passing",
    }
}

/// A gate's outcome in words, with `fail, accepted` when every failed check at it is accepted.
pub fn gate_outcome(gate: &GateCard) -> String {
    match (gate.outcome, gate.accepted) {
        (Some(GateOutcome::Fail), Some(t)) if t.pass == t.of => "fail, accepted".to_owned(),
        (Some(GateOutcome::Fail), Some(t)) if t.pass > 0 => {
            format!("fail ({} of {} accepted)", t.pass, t.of)
        }
        (o, _) => outcome(o).to_owned(),
    }
}

/// The failed checks and the accepted-deviations file's state, in Markdown.
fn deviations(md: &mut String, card: &RunScorecard) {
    let accepted: Vec<(&FailedCheck, &Acceptance)> = card
        .failed_checks
        .iter()
        .filter_map(|c| c.accepted.as_ref().map(|a| (c, a)))
        .collect();
    if !accepted.is_empty() {
        let _ = writeln!(
            md,
            "\n## Failed, accepted\n\nThese checks failed. A named person accepted each as a \
             deviation; none is a pass.\n\n| Gate | Subject | Check | Failure | Reason | Accepted by |\n|---|---|---|---|---|---|"
        );
        for (c, a) in accepted {
            let cell = |s: &str| s.replace('|', "\\|").replace('\n', " ");
            let _ = writeln!(
                md,
                "| {} | {} | {} | {} | {} | {} |",
                check_gate(c),
                cell(&c.subject),
                cell(&c.check),
                cell(&c.message),
                cell(&a.reason),
                cell(&a.accepted_by)
            );
        }
    }
    let Some(file) = &card.accepted_deviations else {
        return;
    };
    if !file.stale.is_empty() || !file.unused.is_empty() || !file.invalid.is_empty() {
        let _ = writeln!(md, "\n## Accepted deviations that match nothing\n");
        for e in &file.stale {
            let _ = writeln!(
                md,
                "- stale: {}: the check passed in this run; remove the entry (the run fails \
                 until it is removed)",
                entry_name(e)
            );
        }
        for e in &file.unused {
            let _ = writeln!(
                md,
                "- unused: {}: this run did not make the check, or cannot tell it passed",
                entry_name(e)
            );
        }
        for e in &file.invalid {
            let _ = writeln!(md, "- invalid: entry {}: {}", e.entry, e.message);
        }
    }
}

/// An accepted-deviations entry's identifier as written, for example `g4b (live) Dash/Zone rectangle`.
pub fn entry_name(e: &DeviationEntry) -> String {
    format!(
        "{} {}{} {}",
        e.gate,
        e.mode
            .as_deref()
            .map(|m| format!("({m}) "))
            .unwrap_or_default(),
        e.subject,
        e.check
    )
}

/// A failed check's gate with its mode, for example `G4a (live)`.
pub fn check_gate(check: &FailedCheck) -> String {
    match check.mode {
        Some(mode) => format!("{} ({})", check.gate.label(), mode.as_str()),
        None => check.gate.label().to_owned(),
    }
}

/// The pull request's description, in Markdown.
pub fn pull_request(card: &RunScorecard) -> String {
    let mut md = String::new();
    let title = card.app.as_ref().map_or("the app", |a| a.title.as_str());
    let _ = writeln!(md, "Migrates **{title}** from `{}`.\n", card.source.file());
    let _ = writeln!(
        md,
        "Verdict: **{}**{}\n",
        verdict(card),
        match card.result {
            RunResult::Passed => String::new(),
            RunResult::PassedWithAcceptedDeviations => format!(
                " ({} failed checks, each accepted as a deviation by a named person: listed \
                 below; not a pass)",
                card.failed_checks.len()
            ),
            RunResult::PassedNotFullyEvaluated => format!(
                " ({} gates not evaluated{}, listed below; not a pass)",
                card.unevaluated.len(),
                if card.unevaluated.iter().all(|u| missing_input(&u.cause)) {
                    " for want of an input"
                } else {
                    ""
                }
            ),
            RunResult::NotFullyCompared => " (not a pass)".to_owned(),
            RunResult::Failed => format!(" ({} problems, listed below)", card.failures.len()),
        }
    );
    if let Some(line) = unevaluated_line(&card.unevaluated) {
        let _ = writeln!(md, "> [!NOTE]\n> {line}.\n");
    }
    if card.result == RunResult::Failed {
        let _ = writeln!(
            md,
            "> [!NOTE]\n> The app does not pass yet: open this pull request as a **draft** and \
             repair it on this branch (commit the repairs; the next migration keeps them once \
             merged). Its catalog entry says `verdict: notPassing`.\n"
        );
    }
    if let Some(fleet) = &card.fleet {
        landing(&mut md, fleet, &card.gates);
    }
    let _ = writeln!(
        md,
        "## Gates\n\n| Gate | Outcome | Passing | Note |\n|---|---|---|---|"
    );
    for gate in &card.gates {
        let _ = writeln!(
            md,
            "| {} | {} | {} | {} |",
            gate_name(gate),
            gate_outcome(gate),
            gate.passing
                .map(|t| format!("{}/{}", t.pass, t.of))
                .unwrap_or_default(),
            gate.reason
                .as_deref()
                .unwrap_or_default()
                .replace('|', "\\|")
        );
    }
    let _ = writeln!(
        md,
        "\n## Worksheets\n\n| Worksheet | Layer | Query | G1 | G4a fixture | G4a live | Live data |\n|---|---|---|---|---|---|---|"
    );
    for sheet in &card.worksheets {
        let _ = writeln!(
            md,
            "| {} | {} | {} | {} | {} | {} | {} |",
            sheet.worksheet.replace('|', "\\|"),
            sheet.layer.as_deref().unwrap_or("-"),
            if sheet.dax {
                sheet.query.as_deref().unwrap_or("-").to_owned()
            } else {
                "placeholder".to_owned()
            },
            outcome(sheet.g1),
            outcome(sheet.g4a_fixture),
            outcome(sheet.g4a_live),
            outcome(sheet.live_data)
        );
    }
    if let Some(speed) = &card.speed {
        let _ = writeln!(
            md,
            "\n## Speed (G5, {})\n\n| Dashboard | Cold median | Warm median | Tableau |\n|---|---|---|---|",
            speed.path
        );
        let ms = |v: Option<f64>| v.map_or("-".to_owned(), |v| format!("{v:.0} ms"));
        for d in &speed.dashboards {
            let _ = writeln!(
                md,
                "| {} | {} | {} | {} |",
                d.dashboard,
                ms(d.cold_median_ms),
                ms(d.warm_median_ms),
                ms(d.tableau_ms)
            );
        }
    }
    if !card.failures.is_empty() {
        let _ = writeln!(md, "\n## Problems\n");
        for failure in &card.failures {
            let _ = writeln!(md, "- {failure}");
        }
    }
    deviations(&mut md, card);
    let skipped = not_counted(card);
    if !skipped.is_empty() {
        let _ = writeln!(md, "\n## Not counted as passes\n");
        for (gate, why) in skipped {
            let _ = writeln!(md, "- {gate}: {why}");
        }
    }
    let _ = writeln!(
        md,
        "\nThe full scorecard is `migration/scorecard.html` in the app. Generated by rayfin-migrate {} at {}.",
        card.tool.version, card.tool.commit
    );
    md
}

/// The pull request's section on how the app landed: regeneration, conflicts, library, checks.
fn landing(md: &mut String, fleet: &FleetSummary, gates: &[GateCard]) {
    let _ = writeln!(md, "## Landing\n");
    if let Some(regen) = &fleet.regeneration {
        let how = match regen.method {
            MergeMethod::First => "first generation: the tool's output as is".to_owned(),
            MergeMethod::ThreeWay => format!(
                "regeneration, merged three ways with `{}` on `main` from the baseline recorded in \
                 its catalog entry ({})",
                fleet.app_dir,
                regen
                    .previous_baseline
                    .as_deref()
                    .map_or_else(|| "none".to_owned(), |b| format!("tree `{b}`"))
            ),
            MergeMethod::TwoWay => format!(
                "regeneration of an app whose catalog entry records no baseline: merged two ways \
                 with `{}` on `main`, so every line that differs from the new output is a conflict",
                fleet.app_dir
            ),
        };
        let _ = writeln!(md, "- How: {how}.");
        let _ = writeln!(
            md,
            "- The tool's untouched output: tree `{}` on `generated/<slug>`, the baseline of the \
             next migration.",
            regen.baseline
        );
        if regen.hand_edits {
            let _ = writeln!(
                md,
                "- Hand edits made on `main` since the last migration are kept where the tool did \
                 not change the same lines."
            );
        }
        if !regen.changed_by_hand.is_empty() {
            let _ = writeln!(
                md,
                "- Changed by hand (the app as it lands differs from the tool's output): {}.",
                regen
                    .changed_by_hand
                    .iter()
                    .map(|f| format!("`{}/{f}`", fleet.app_dir))
                    .collect::<Vec<_>>()
                    .join(", ")
            );
        }
        if regen.conflicts.is_empty() {
            let _ = writeln!(md, "- Conflicts: none.");
        } else {
            let _ = writeln!(
                md,
                "- **Conflicts: {}.** Hand edits and the tool's new output changed the same lines. \
                 Each file below holds conflict markers (`<<<<<<< rayfin-migrate/main`, \
                 `||||||| rayfin-migrate/baseline`, `>>>>>>> rayfin-migrate/generated`); resolve \
                 them on this branch, then delete `migration/conflicts.json`. The fleet's checks \
                 fail until then.\n\n| File | Conflict |\n|---|---|",
                regen.conflicts.len()
            );
            for conflict in &regen.conflicts {
                let _ = writeln!(
                    md,
                    "| `{}/{}` | {} |",
                    fleet.app_dir,
                    conflict.path,
                    conflict_text(conflict.kind)
                );
            }
            let _ = writeln!(md);
        }
    }
    if let Some(library) = &fleet.library {
        if library.changed {
            let from = library.from.as_deref().unwrap_or("an unrecorded commit");
            let _ = writeln!(
                md,
                "- **The component library changes** (`packages/kit`, built from `{from}` → `{}`), \
                 in a commit of its own before the app's.",
                library.to
            );
            if !library.affected.is_empty() {
                let _ = writeln!(
                    md,
                    "  Other apps use it and were **not re-gated**: {}.",
                    library
                        .affected
                        .iter()
                        .map(|a| format!("`{a}`"))
                        .collect::<Vec<_>>()
                        .join(", ")
                );
            }
        } else {
            let _ = writeln!(md, "- The component library is unchanged.");
        }
    }
    match &fleet.checked {
        Some(CheckScope::App { app }) => {
            let _ = writeln!(md, "- The fleet's checks covered `{app}` only.");
        }
        Some(CheckScope::All { reason }) => {
            let _ = writeln!(md, "- The fleet's checks covered every app: {reason}.");
        }
        None => {}
    }
    let _ = writeln!(md);
    if let Some(landed) = &fleet.landed {
        landed_gates(md, landed, gates);
    }
}

/// The gates on the app as it lands, next to the same gates on the tool's output.
fn landed_gates(md: &mut String, landed: &LandedGates, gates: &[GateCard]) {
    let _ = writeln!(
        md,
        "### Gates on the app as it lands\n\nThe run's gates (under Gates) judge the tool's untouched output. \
         The app as it lands keeps hand edits, so G6 and the fixture gates ran on it again. A \
         gate whose outcome differs was changed by hand: a deliberate change (a chart redrawn on \
         purpose fails G4a against Tableau) is a deviation to accept; anything else is to repair \
         on this branch. The accepted deviations on `main` mark the G4 checks they cover here \
         too; G6 on the app as it lands cannot be accepted.\n\n| Gate | Tool's output | As it lands | Note |\n|---|---|---|---|"
    );
    for card in &landed.gates {
        let output = gates
            .iter()
            .find(|g| g.gate == card.gate && g.mode == card.mode)
            .map_or_else(|| outcome(None).to_owned(), gate_outcome);
        let name = gate_name(card);
        let note = if landed.differ.contains(&name) {
            "**changed by hand**".to_owned()
        } else {
            String::new()
        };
        let note = if card.gate == GateId::G6 && card.outcome == Some(GateOutcome::Fail) {
            format!("{note} fails the run: the app as it lands must build")
                .trim()
                .to_owned()
        } else {
            note
        };
        let reason = card
            .reason
            .as_deref()
            .unwrap_or_default()
            .replace('|', "\\|");
        let _ = writeln!(
            md,
            "| {name} | {output} | {} | {} |",
            gate_outcome(card),
            [note, reason]
                .into_iter()
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join("; ")
        );
    }
    if !landed.failed_checks.is_empty() {
        let _ = writeln!(md, "\nFailed on the app as it lands:\n");
        let one = |s: &str| s.replace('\n', " ");
        for c in &landed.failed_checks {
            let _ = writeln!(
                md,
                "- {} {} {}: {}{}",
                check_gate(c),
                one(&c.subject),
                one(&c.check),
                one(&c.message),
                if c.accepted.is_some() {
                    " (fail, accepted)"
                } else {
                    ""
                }
            );
        }
    }
    let _ = writeln!(md);
}

fn conflict_text(kind: ConflictKind) -> &'static str {
    match kind {
        ConflictKind::Content => "both changed the same lines",
        ConflictKind::AddAdd => "added by hand and now generated, with different content",
        ConflictKind::ModifyDelete => "edited by hand; the tool no longer generates it",
        ConflictKind::DeleteModify => "deleted by hand; the tool changed it",
        ConflictKind::Binary => "a binary file both changed: the version on main is kept",
        _ => "see git's message",
    }
}

/// The landing commit's message.
pub fn commit_message(card: &RunScorecard, slug: &str) -> String {
    let title = card.app.as_ref().map_or(slug, |a| a.title.as_str());
    let pass = card
        .gates
        .iter()
        .filter(|g| g.outcome == Some(GateOutcome::Pass))
        .map(gate_name)
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "Migrate {title} ({slug})\n\nGenerated by rayfin-migrate {} at {} from {}{}.\n\
         Verdict: {}. Gates passing: {}.\n\n{}: {slug}\n",
        card.tool.version,
        card.tool.commit,
        card.source.file(),
        card.source
            .workbook()
            .map_or_else(String::new, |w| format!(" (sha256 {})", w.sha256)),
        verdict(card),
        if pass.is_empty() {
            "none".to_owned()
        } else {
            pass
        },
        crate::land::TRAILER,
    )
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn identity() -> Identity {
        Identity {
            tool: ToolIdentity {
                version: "0.0.0".into(),
                commit: "abc".into(),
            },
            packages: None,
            workbook: WorkbookIdentity {
                file: "w.twbx".into(),
                sha256: "00".into(),
                view_url: "https://example.invalid/view".into(),
                capture_sha256: None,
                evidence_sha256: None,
                capture: None,
                evidence: None,
                sample: None,
            },
            lakehouse: "lh".into(),
            rules: BTreeMap::new(),
        }
    }

    #[test]
    fn zone_visibility_fails_a_run_for_every_condition_and_is_never_accepted() {
        use crate::accepted::{Loaded, parse};
        use crate::fingerprint::Prints;
        let mut v: serde_json::Value =
            serde_json::from_str(include_str!("../../assemble/tests/golden/app-input.json"))
                .unwrap();
        v["sheets"] = serde_json::json!([]);
        v["dashboards"].as_array_mut().unwrap().truncate(1);
        v["dashboards"][0]["zones"] = serde_json::json!([]);
        v["dashboards"][0]["omissions"] = serde_json::json!([
            {"construct": "zoneVisibility", "detail": "<opening state>"},
            {"construct": "zoneVisibility", "detail": "another condition"}
        ]);
        let results = Results {
            input: Some(serde_json::from_value(v).unwrap()),
            app_worksheets: Some(Vec::new()),
            ..Results::default()
        };
        let mut card = scorecard(identity(), &results, Vec::new(), BTreeMap::new());
        assert_eq!(
            card.omissions,
            BTreeMap::from([("zoneVisibility".to_owned(), 2)])
        );
        assert!(card.placeholders.is_empty());
        let migrated = card.migrated.as_ref().unwrap();
        assert!(!migrated.app_complete);
        assert_eq!(migrated.causes["zoneVisibility"], 2);
        // Once among the run's failures and once in the dashboard's own row.
        let page = crate::page::render(&card);
        assert_eq!(page.matches("&lt;opening state&gt;").count(), 2);
        assert!(page.contains("<code>zoneVisibility</code></td><td class=\"n\">2</td>"));
        assert!(!page.contains("<opening state>"));

        // Nothing else fails: the omissions alone keep the run from passing, as a placeholder
        // does, and an accepted deviation that names them changes nothing.
        for gate in &mut card.gates {
            gate.outcome = Some(GateOutcome::Pass);
        }
        card.unevaluated.clear();
        let name = card.dashboards[0].dashboard.clone();
        let entry = format!(
            "version: 1\naccepted:\n  - gate: g4b\n    mode: fixture\n    subject: {name}\n    \
             check: zoneVisibility\n    reason: r\n    acceptedBy: A. Person\n"
        );
        let accepted = Loaded {
            file: "apps/x/accepted-deviations.yaml".into(),
            source: "main".into(),
            commit: None,
            entries: parse(&entry).unwrap(),
            error: None,
        };
        for loaded in [None, Some(&accepted)] {
            settle(&mut card, loaded, card_failures);
            assert_eq!(card.result, RunResult::Failed);
            assert_eq!(
                card.failures,
                [
                    format!("dashboard {name}: <opening state>"),
                    format!("dashboard {name}: another condition")
                ]
            );
        }
        let none = BTreeMap::new();
        let entry = crate::catalog::entry(&card, "d", None, &Prints::default(), &none, None);
        assert_eq!(entry.verdict, rfm_ir::catalog::Verdict::NotPassing);
    }

    #[test]

    fn a_map_its_run_holds_back_keeps_its_workbook_from_being_wholly_migrated() {
        let sheet = |name: &str, blockers: &[&str]| -> WorksheetScore {
            serde_json::from_value(serde_json::json!({
                "worksheet": name, "planned": true, "dax": true, "readsClock": false,
                "blockers": blockers,
            }))
            .unwrap()
        };
        let app = vec![rfm_ir::reach::AppWorksheet {
            name: "map".into(),
            reach: vec![rfm_ir::reach::Reach::Dashboard],
        }];
        let none = BTreeMap::new();
        let placed = migrated(
            &app,
            &[sheet("map", &[])],
            Some((&none, &none)),
            &BTreeSet::new(),
        );
        assert!(placed.wholly(), "{placed:?}");
        let held = sheet(
            "map",
            &["PLN0107 geocode:unplacedMembers: 28 of 201 marks with a place"],
        );
        let held = migrated(&app, &[held], Some((&none, &none)), &BTreeSet::new());
        assert!(!held.wholly());
        assert_eq!(held.causes, BTreeMap::from([("geocode".to_owned(), 1)]));
    }

    #[test]
    fn a_tab_pages_hovers_are_read_as_its_view_and_a_storys_are_not() {
        let tooltips = |zone: i64, hovered: u32| {
            serde_json::json!({"status": "captured", "value": [
                {"zone": zone, "hovered": hovered, "shown": 0, "samples": []}
            ]})
        };
        let rect = serde_json::json!({"x": 0, "y": 0, "width": 10, "height": 10});
        // Tableau numbers a lone worksheet's zones itself: here the view is 12, not the page's 2.
        let zones = serde_json::json!([
            {"id": 11, "kind": "layout-basic", "rect": rect},
            {"id": 12, "kind": "viz", "rect": rect}
        ]);
        let capture = serde_json::json!({
            "schemaVersion": 2,
            "viewUrl": "https://tableau.example/views/W/D",
            "provenance": {"capturedAt": "", "browser": {"name": "", "version": "", "userAgent": ""},
                           "harnessVersion": "", "embeddingApi": ""},
            "viewport": {"width": 1000, "height": 800},
            "fonts": {"status": "captured", "value": []},
            "scenarios": [{"id": "default", "totalMs": 0, "sheets": [
                {"name": "D", "sheetType": "dashboard", "zones": [], "tooltips": tooltips(7, 4)},
                {"name": "Tab", "sheetType": "worksheet", "zones": zones, "tooltips": tooltips(12, 5)},
                {"name": "Told", "sheetType": "worksheet", "zones": zones,
                 "storyPoint": {"story": "S", "index": 1, "caption": ""},
                 "tooltips": tooltips(12, 6)}
            ]}],
            "timings": {"firstInteractiveMs": 0, "loadAttempts": 1, "totalMs": 0}
        });
        serde_json::from_value::<rfm_ir::oracle::EvidenceCapture>(capture.clone())
            .expect("an evidence capture");
        let read = tooltip_evidence(&serde_json::to_vec(&capture).unwrap());
        assert_eq!(
            read,
            BTreeMap::from([
                (("D".to_owned(), 7), (4, 0)),
                (("Tab".to_owned(), TAB_VIEW_ZONE), (5, 0)),
            ])
        );
    }

    fn tooltip_zone() -> rfm_ir::app::ZoneModule {
        serde_json::from_value(serde_json::json!({
            "zone": "zone:7", "zoneId": 7, "domId": "zone-7",
            "rect": {"x": 0, "y": 0, "width": 10, "height": 10},
            "frame": {
                "margin": {"top": 0, "right": 0, "bottom": 0, "left": 0},
                "padding": {"top": 0, "right": 0, "bottom": 0, "left": 0}
            },
            "content": {"kind": "frame"}
        }))
        .unwrap()
    }

    #[test]
    fn a_zones_tooltips_agree_differ_or_say_why_they_were_not_compared() {
        let zone = tooltip_zone();
        let report = |checks: serde_json::Value| -> G4cReport {
            serde_json::from_value(serde_json::json!({
                "app": "a", "outcome": "pass",
                "evidence": {"status": "compared"},
                "dashboards": [{
                    "dashboard": "D", "domId": "d", "outcome": "pass",
                    "zones": [{"zone": "zone-7", "outcome": "pass", "checks": checks}]
                }]
            }))
            .unwrap()
        };
        let mut results = Results::default();
        let line = |results: &Results, report: &G4cReport, off: bool| {
            let l = zone_tooltips(results, report, "D", &zone, off, None);
            (l.status, l.compared, l.agreeing, l.differing, l.reason)
        };
        let passed = report(serde_json::json!([]));
        // No hover counts for the zone: nothing to say the check compared anything.
        assert_eq!(
            line(&results, &passed, false),
            (
                TooltipsStatus::NotEvaluated,
                0,
                0,
                0,
                Some("noEvidence".into())
            )
        );
        results.tooltip_evidence.insert(("D".into(), 7), (4, 3));
        assert_eq!(
            line(&results, &passed, false),
            (TooltipsStatus::Agreeing, 3, 3, 0, None)
        );
        results.tooltip_evidence.insert(("D".into(), 7), (4, 0));
        assert_eq!(
            line(&results, &passed, true),
            (TooltipsStatus::SwitchedOff, 0, 0, 0, None)
        );
        assert_eq!(
            line(&results, &passed, false).4.as_deref(),
            Some("hoverMissed")
        );
        results.tooltip_evidence.insert(("D".into(), 7), (4, 3));
        let differing = report(serde_json::json!([{
            "check": "tooltips", "outcome": "fail",
            "differences": [
                {"kind": "text", "at": "zone 7 sample 2, line 1", "expected": "a", "actual": "b"},
                {"kind": "text", "at": "zone 7 sample 2, line 3", "expected": "c", "actual": "d"}
            ]
        }]));
        assert_eq!(
            line(&results, &differing, false),
            (TooltipsStatus::Differing, 3, 2, 1, None)
        );
        // The gate's line says the app shows no tooltip on any mark: a failure of its own, apart
        // from a differing text, whatever the differences' wording.
        let none_check = serde_json::json!([{
            "check": "tooltips", "outcome": "fail",
            "differences": [
                {"kind": "tooltip", "at": "zone 7 sample 1", "expected": "a",
                 "actual": "(the app shows no tooltip)"},
                {"kind": "tooltip", "at": "zone 7 sample 2", "expected": "c",
                 "actual": "(the app shows no tooltip)"}
            ]
        }]);
        let gate_line = |status: &str| -> rfm_ir::gates::TooltipLine {
            serde_json::from_value(serde_json::json!({
                "version": rfm_ir::gates::TOOLTIP_LINE_VERSION,
                "dashboard": "D", "zone": "zone-7", "zoneId": 7, "worksheet": "W",
                "tableauShows": "responsive", "status": status,
                "compared": 2, "agreeing": 0, "differing": 2,
                "coverage": {"hovered": 2, "of": 0, "rule": ""},
                "appShowsNone": status == "appShowsNone", "shapes": 0, "shapesSeen": 0
            }))
            .unwrap()
        };
        let mut none = report(none_check.clone());
        none.tooltips.push(gate_line("appShowsNone"));
        assert_eq!(
            line(&results, &none, false),
            (TooltipsStatus::AppShowsNone, 2, 0, 2, None)
        );
        // The same differences on a line the gate calls differing (the app's tooltips are those
        // of a zone drawn over this one, say): differing, not "shows none".
        let mut over = report(none_check);
        over.tooltips.push(gate_line("differing"));
        assert_eq!(line(&results, &over, false).0, TooltipsStatus::Differing);
        // Some of the app's tooltips exist and none matches: differing, not "shows none".
        let unmatched = report(serde_json::json!([{
            "check": "tooltips", "outcome": "fail",
            "differences": [{"kind": "tooltip", "at": "zone 7 sample 1", "expected": "a",
                             "actual": "(none of the app's 5 tooltip(s))"}]
        }]));
        assert_eq!(
            line(&results, &unmatched, false).0,
            TooltipsStatus::Differing
        );
        let unmade = report(serde_json::json!([{
            "check": "tooltips", "outcome": "notEvaluable",
            "notEvaluable": {"reason": "evidenceInsufficient", "message": "m"}
        }]));
        assert_eq!(
            line(&results, &unmade, false).4.as_deref(),
            Some("hoverMissed")
        );
        assert_eq!(sample_of("zone 7 sample 12, line 1"), Some("12"));
        assert_eq!(sample_of("zone 7"), None);
    }

    #[test]
    fn unpaired_scorecard_projects_gate_counts_instead_of_capture_counts() {
        let report: G4cReport = serde_json::from_value(serde_json::json!({
            "app": "a", "outcome": "pass", "evidence": {"status": "compared"}, "dashboards": [{
                "dashboard": "D", "domId": "d", "outcome": "pass",
                "zones": [{"zone": "zone-7", "outcome": "pass"}]
            }],
            "tooltips": [{
                "version": rfm_ir::gates::TOOLTIP_LINE_VERSION,
                "dashboard": "D", "zone": "zone-7", "zoneId": 7, "worksheet": "W",
                "tableauShows": "responsive", "status": "agreeing",
                "compared": 3, "agreeing": 3, "differing": 0, "unpaired": 2,
                "unpairedBy": {"noSuchMark": 2},
                "coverage": {"hovered": 5, "of": 3, "rule": ""},
                "appShowsNone": false, "shapes": 1, "shapesSeen": 1
            }]
        }))
        .unwrap();
        let mut results = Results::default();
        results.tooltip_evidence.insert(("D".into(), 7), (5, 5));
        let line = zone_tooltips(&results, &report, "D", &tooltip_zone(), false, None);
        assert_eq!((line.compared, line.agreeing, line.differing), (3, 3, 0));
        assert_eq!(line.status, TooltipsStatus::Agreeing);
        assert_eq!(serde_json::to_value(line).unwrap()["unpaired"], 2);
    }

    #[test]
    fn a_run_without_data_or_app_does_not_pass_and_lists_gates_not_run() {
        let mut results = Results::default();
        results.reasons.insert(
            (GateId::G4a, Some(DataMode::Live)),
            "the data path did not complete".into(),
        );
        let card = scorecard(identity(), &results, Vec::new(), BTreeMap::new());
        assert!(!card.passed);
        assert!(card.failures.iter().any(|f| f.contains("data path")));
        let skipped = not_counted(&card);
        assert!(
            skipped
                .iter()
                .any(|(g, why)| g == "G4a (live)"
                    && why == "not run: the data path did not complete")
        );
        assert_eq!(card.tokens, 0);
        let md = pull_request(&card);
        assert!(md.contains("| G4a (live) | not run |"));
        assert!(commit_message(&card, "app").starts_with("Migrate app (app)\n\n"));
    }

    #[test]
    fn a_worksheet_blocked_on_the_clock_reads_it_and_the_scorecard_keeps_the_captures_instant() {
        let mut results = Results {
            captured_at: Some("2030-01-01T00:00:00Z".into()),
            ..Results::default()
        };
        results.data_blockers = BTreeMap::from([
            (
                "Today".to_owned(),
                vec!["PLN0010 clock:asOf: TODAY() reads the clock".to_owned()],
            ),
            (
                "Calc".to_owned(),
                vec!["PLN0001 tableCalc: a clock-free table calculation".to_owned()],
            ),
        ]);
        assert!(reads_clock(&results, "Today"));
        assert!(!reads_clock(&results, "Calc"));
        let card = scorecard(identity(), &results, Vec::new(), BTreeMap::new());
        assert_eq!(card.captured_at.as_deref(), Some("2030-01-01T00:00:00Z"));
    }

    #[test]
    fn a_failed_step_fails_the_run() {
        let results = Results::default();
        let steps = vec![StepScore {
            step: "deploy".into(),
            status: StepStatus::Failed,
            seconds: 1.0,
            detail: Some("rayfin up failed".into()),
            pages: Vec::new(),
            carried: None,
        }];
        let card = scorecard(identity(), &results, steps, BTreeMap::new());
        assert!(
            card.failures
                .contains(&"step deploy failed: rayfin up failed".to_owned())
        );
    }

    #[test]
    fn accepted_deviations_settle_three_ways_and_never_cover_a_step_or_a_gate_alone() {
        use crate::accepted::{Loaded, parse};
        let idle = "version: 1\naccepted:\n  - gate: g5\n    subject: Board\n    check: idleLoad\n    reason: cold start\n    acceptedBy: A. Person\n";
        let check = |check: &str| FailedCheck {
            gate: GateId::G5,
            mode: None,
            subject: "Board".into(),
            check: check.into(),
            message: "over the ceiling".into(),
            accepted: None,
        };
        let loaded = |text: &str| Loaded {
            file: "apps/x/accepted-deviations.yaml".into(),
            source: "main".into(),
            commit: Some("c".into()),
            entries: parse(text).unwrap(),
            error: None,
        };
        let base = || {
            let mut card = scorecard(identity(), &Results::default(), Vec::new(), BTreeMap::new());
            for gate in &mut card.gates {
                gate.outcome = Some(GateOutcome::Pass);
            }
            let g5 = card
                .gates
                .iter_mut()
                .find(|g| g.gate == GateId::G5)
                .unwrap();
            g5.outcome = Some(GateOutcome::Fail);
            card.failed_checks = vec![check("idleLoad")];
            card
        };

        // Every failed check accepted: passed with accepted deviations, never a pass.
        let mut card = base();
        settle(&mut card, Some(&loaded(idle)), card_failures);
        assert_eq!(card.result, RunResult::PassedWithAcceptedDeviations);
        assert!(!card.passed && card.failures.is_empty());
        let g5 = card.gates.iter().find(|g| g.gate == GateId::G5).unwrap();
        assert_eq!(g5.accepted, Some(Tally { pass: 1, of: 1 }));
        assert_eq!(gate_outcome(g5), "fail, accepted");
        let md = pull_request(&card);
        assert!(md.contains("passed with accepted deviations"), "{md}");
        assert!(md.contains("| G5 | Board | idleLoad |"), "{md}");
        assert!(!md.contains("**draft**"));

        // No file: the same failure fails the run.
        let mut card = base();
        settle(&mut card, None, card_failures);
        assert_eq!(card.result, RunResult::Failed);
        assert!(
            card.failures
                .contains(&"G5 fails: Board idleLoad".to_owned())
        );

        // One of two failed checks accepted: the gate still fails.
        let mut card = base();
        card.failed_checks.push(check("warmCeiling"));
        settle(&mut card, Some(&loaded(idle)), card_failures);
        assert_eq!(card.result, RunResult::Failed);
        assert_eq!(card.failures, ["G5 fails: Board warmCeiling"]);

        // A gate that fails with no failed check to name cannot be accepted.
        let mut card = base();
        card.failed_checks.clear();
        settle(&mut card, Some(&loaded(idle)), card_failures);
        assert_eq!(card.result, RunResult::Failed);
        assert_eq!(card.accepted_deviations.as_ref().unwrap().unused.len(), 1);

        // A failed step fails the run, whatever is accepted.
        let mut card = base();
        card.steps.push(StepScore {
            step: "deploy".into(),
            status: StepStatus::Failed,
            seconds: 1.0,
            detail: None,
            pages: Vec::new(),
            carried: None,
        });
        settle(&mut card, Some(&loaded(idle)), card_failures);
        assert_eq!(card.result, RunResult::Failed);

        // A file that cannot be read fails the run.
        let mut card = base();
        let mut broken = loaded(idle);
        broken.error = Some("not YAML".into());
        settle(&mut card, Some(&broken), card_failures);
        assert_eq!(card.result, RunResult::Failed);
        assert!(card.failures.iter().any(|f| f.contains("cannot be read")));

        // The check was made and passed: the entry is stale, and the run fails until a person
        // removes it.
        let mut card = base();
        card.failed_checks.clear();
        for gate in &mut card.gates {
            gate.outcome = Some(GateOutcome::Pass);
        }
        settle(&mut card, Some(&loaded(idle)), card_failures);
        assert_eq!(card.result, RunResult::Failed);
        assert_eq!(card.accepted_deviations.as_ref().unwrap().stale.len(), 1);
        assert_eq!(
            card.failures,
            [
                "a stale accepted deviation in apps/x/accepted-deviations.yaml: g5 Board \
                 idleLoad passed in this run; a person must remove the entry"
            ]
        );
        assert!(pull_request(&card).contains("- stale: g5 Board idleLoad"));

        // The check was not made (G5 not evaluable): the entry is unused, and the run passes.
        let mut card = base();
        card.failed_checks.clear();
        for gate in &mut card.gates {
            gate.outcome = Some(if gate.gate == GateId::G5 {
                GateOutcome::NotEvaluable
            } else {
                GateOutcome::Pass
            });
        }
        settle(&mut card, Some(&loaded(idle)), card_failures);
        assert_eq!(card.result, RunResult::Passed);
        assert!(card.passed);
        let file = card.accepted_deviations.as_ref().unwrap();
        assert!(file.stale.is_empty());
        assert_eq!(file.unused.len(), 1);
    }

    #[test]
    fn a_workbook_whose_worksheets_g1_judged_none_of_fails_until_a_person_accepts_it() {
        use crate::accepted::{Loaded, parse};
        use crate::data::{DataOutcome, DataSheet};
        let sheet = |name: &str, g1| DataSheet {
            name: name.into(),
            planned: true,
            blockers: vec![],
            warnings: vec![],
            rows: None,
            median_warm_ms: None,
            g1,
            error: None,
            cause: None,
            detail: None,
            fused_failure: None,
            fused_detail: None,
            evidence: None,
            domains: vec![],
            clock_matched_earlier: None,
        };
        let results = |g1| Results {
            data: Some(DataOutcome {
                geographic: BTreeMap::new(),
                model: "m".into(),
                model_id: None,
                steps: vec![],
                sheets: vec![sheet("A", Some(GateOutcome::NotEvaluable)), sheet("B", g1)],
                g0: Some(GateOutcome::Pass),
                queries: Default::default(),
                plan: rfm_ir::plan::DataPlan {
                    workbook: rfm_ir::NodeId::root(rfm_ir::workbook::kind::WORKBOOK, "w"),
                    designs: vec![],
                    inputs: vec![],
                    worksheets: vec![],
                    fused: vec![],
                    requests: vec![],
                    unserved_actions: vec![],
                    actions: vec![],
                    highlights: vec![],
                    highlighters: vec![],
                },
                capture: "c.json".into(),
                key: "k".into(),
                artifacts: BTreeMap::new(),
                unheld_dates: vec![],
                items: Default::default(),
                prints: Default::default(),
            }),
            ..Results::default()
        };
        let none = results(None);
        let checks = failed_checks(&none);
        assert_eq!(
            checks
                .iter()
                .map(|c| (c.gate, c.subject.as_str(), c.check.as_str()))
                .collect::<Vec<_>>(),
            [(GateId::G1, WORKBOOK_SUBJECT, NONE_JUDGED)]
        );
        let card = scorecard(identity(), &none, Vec::new(), BTreeMap::new());
        let g1 = card.gates.iter().find(|g| g.gate == GateId::G1).unwrap();
        assert_eq!(g1.outcome, Some(GateOutcome::Fail));
        assert!(g1.reason.as_deref().unwrap().contains("none of the 2"));
        assert!(
            card.failures
                .contains(&"G1 fails: workbook noneJudged".to_owned()),
            "{:?}",
            card.failures
        );

        // A named person may accept it; with every other gate passing, the run passes with the
        // deviation accepted.
        let entry = "version: 1\naccepted:\n  - gate: g1\n    subject: workbook\n    check: noneJudged\n    reason: published only as a story\n    acceptedBy: A. Person\n";
        let loaded = Loaded {
            file: "apps/x/accepted-deviations.yaml".into(),
            source: "main".into(),
            commit: None,
            entries: parse(entry).unwrap(),
            error: None,
        };
        let mut card = scorecard(identity(), &none, Vec::new(), BTreeMap::new());
        for gate in card.gates.iter_mut().filter(|g| g.gate != GateId::G1) {
            gate.outcome = Some(GateOutcome::Pass);
        }
        for sheet in &mut card.worksheets {
            sheet.dax = true;
        }
        settle(&mut card, Some(&loaded), card_failures);
        assert_eq!(card.result, RunResult::PassedWithAcceptedDeviations);

        // One worksheet judged: the check passes, G1 is not evaluable as before, and the entry is
        // stale.
        let one = results(Some(GateOutcome::Pass));
        assert!(failed_checks(&one).is_empty());
        let mut card = scorecard(identity(), &one, Vec::new(), BTreeMap::new());
        let g1 = card.gates.iter().find(|g| g.gate == GateId::G1).unwrap();
        assert_eq!(g1.outcome, Some(GateOutcome::NotEvaluable));
        settle(&mut card, Some(&loaded), card_failures);
        assert_eq!(card.accepted_deviations.as_ref().unwrap().stale.len(), 1);

        // A fixture-only run: its offline plan judges nothing, so G1 is not run (not failed,
        // not passed) and the run is never passed, whatever its other gates say.
        let offline = Results {
            fixture_only: true,
            ..results(None)
        };
        assert!(failed_checks(&offline).is_empty());
        let card = scorecard(identity(), &offline, Vec::new(), BTreeMap::new());
        assert!(card.fixture_only);
        let g1 = card.gates.iter().find(|g| g.gate == GateId::G1).unwrap();
        assert_eq!(g1.outcome, None);
        assert_eq!(card.result, RunResult::Failed);
        assert_eq!(card.failures[0], FIXTURE_ONLY_FAILURE);
    }

    #[test]
    fn a_failing_filter_control_fails_the_run_and_one_without_domains_leaves_it_unevaluated() {
        use crate::data::{
            DOMAINS_NOT_CAPTURED, DataOutcome, DataSheet, DomainCheck, FILTERS_NOT_CAPTURED,
        };
        let control =
            |outcome: Option<GateOutcome>, rule: Option<char>, cause: Option<&str>| DomainCheck {
                field: "[Region]".into(),
                outcome,
                rule,
                cause: cause.map(str::to_owned),
                error: None,
                listed: outcome.map(|_| 4),
                captured: outcome.map(|o| if o == GateOutcome::Pass { 4 } else { 5 }),
                members: true,
            };
        let results = |domains: Vec<DomainCheck>| Results {
            data: Some(DataOutcome {
                geographic: BTreeMap::new(),
                model: "m".into(),
                model_id: None,
                steps: vec![],
                sheets: vec![DataSheet {
                    name: "A".into(),
                    planned: true,
                    blockers: vec![],
                    warnings: vec![],
                    rows: None,
                    median_warm_ms: None,
                    g1: Some(GateOutcome::Pass),
                    error: None,
                    cause: None,
                    detail: None,
                    fused_failure: None,
                    fused_detail: None,
                    evidence: None,
                    domains,
                    clock_matched_earlier: None,
                }],
                g0: Some(GateOutcome::Pass),
                queries: Default::default(),
                plan: rfm_ir::plan::DataPlan {
                    workbook: rfm_ir::NodeId::root(rfm_ir::workbook::kind::WORKBOOK, "w"),
                    designs: vec![],
                    inputs: vec![],
                    worksheets: vec![],
                    fused: vec![],
                    requests: vec![],
                    unserved_actions: vec![],
                    actions: vec![],
                    highlights: vec![],
                    highlighters: vec![],
                },
                capture: "c.json".into(),
                key: "k".into(),
                artifacts: BTreeMap::new(),
                unheld_dates: vec![],
                items: Default::default(),
                prints: Default::default(),
            }),
            ..Results::default()
        };
        // Every other gate passes, so that the run's result is the domain gate's.
        let judge = |domains: Vec<DomainCheck>| {
            let mut card = scorecard(identity(), &results(domains), Vec::new(), BTreeMap::new());
            for gate in card.gates.iter_mut().filter(|g| g.gate != GateId::Domains) {
                gate.outcome = Some(GateOutcome::Pass);
            }
            card.worksheets[0].dax = true;
            settle(&mut card, None, card_failures);
            card
        };
        let domains = |card: &RunScorecard| {
            let gate = card
                .gates
                .iter()
                .find(|g| g.gate == GateId::Domains)
                .unwrap();
            (gate.outcome, card.worksheets[0].domains.clone().unwrap())
        };

        // Rule a passes and a relevant slider the page does not show is not evaluable: a pass.
        let card = judge(vec![
            control(Some(GateOutcome::Pass), Some('a'), None),
            control(
                Some(GateOutcome::NotEvaluable),
                Some('b'),
                Some("relevantSliderUnmeasured"),
            ),
        ]);
        assert_eq!(card.result, RunResult::Passed, "{:?}", card.failures);
        let (outcome, sheet) = domains(&card);
        assert_eq!(outcome, Some(GateOutcome::Pass));
        assert_eq!(sheet.rules["a"].pass, 1);
        assert_eq!(sheet.rules["b"].not_evaluable, 1);

        // A control that lists 4 where its page shows 5 fails the run; G1 is untouched.
        let card = judge(vec![control(Some(GateOutcome::Fail), Some('a'), None)]);
        assert_eq!(card.result, RunResult::Failed);
        assert_eq!(
            card.failed_checks
                .iter()
                .map(|c| (c.gate, c.subject.as_str(), c.check.as_str()))
                .collect::<Vec<_>>(),
            [(GateId::Domains, "A", "domain:[Region]")]
        );
        assert!(
            card.failures.iter().any(|f| f.starts_with("Domains fails")),
            "{:?}",
            card.failures
        );
        let (outcome, sheet) = domains(&card);
        assert_eq!(outcome, Some(GateOutcome::Fail));
        assert_eq!(
            sheet.failures,
            ["[Region]: the control lists 4 value(s) where its worksheet's page shows 5"]
        );
        assert_eq!(card.worksheets[0].g1, Some(GateOutcome::Pass));

        // A capture without domains: not fully evaluated, with the command that takes them.
        let card = judge(vec![control(None, None, Some(DOMAINS_NOT_CAPTURED))]);
        assert_eq!(card.result, RunResult::PassedNotFullyEvaluated);
        assert_eq!(card.unevaluated.len(), 1);
        assert_eq!(card.unevaluated[0].gate, GateId::Domains);
        assert!(card.unevaluated[0].supply.contains("without --no-domains"));
        let (outcome, sheet) = domains(&card);
        assert_eq!(outcome, Some(GateOutcome::NotEvaluable));
        assert_eq!(sheet.not_judged[DOMAINS_NOT_CAPTURED], 1);

        // A capture that holds no filters of the worksheet: not fully evaluated either, naming
        // the worksheet and the scenario step that would read them; a passing control beside it
        // does not make it a pass.
        let card = judge(vec![
            control(Some(GateOutcome::Pass), Some('c'), None),
            control(None, None, Some(FILTERS_NOT_CAPTURED)),
        ]);
        assert_eq!(card.result, RunResult::PassedNotFullyEvaluated);
        assert_eq!(
            card.unevaluated
                .iter()
                .map(|u| (u.gate, u.cause.as_str()))
                .collect::<Vec<_>>(),
            [(GateId::Domains, FILTERS_NOT_CAPTURED)]
        );
        assert!(card.unevaluated[0].supply.contains("`A`"));
        assert!(card.unevaluated[0].supply.contains("activateSheet"));
        let (outcome, sheet) = domains(&card);
        assert_eq!(outcome, Some(GateOutcome::Pass));
        let gate = card
            .gates
            .iter()
            .find(|g| g.gate == GateId::Domains)
            .unwrap();
        assert!(
            gate.reason
                .as_deref()
                .is_some_and(|r| r.contains("1 filter control(s) not compared")),
            "{:?}",
            gate.reason
        );
        assert_eq!(sheet.not_judged[FILTERS_NOT_CAPTURED], 1);

        // ...and a failing control still fails the run.
        let card = judge(vec![
            control(Some(GateOutcome::Fail), Some('a'), None),
            control(None, None, Some(FILTERS_NOT_CAPTURED)),
        ]);
        assert_eq!(card.result, RunResult::Failed);
    }

    /// The run's result and the catalog entry's verdict say one thing: the run passes (with
    /// accepted deviations) exactly when the entry is a pass (with accepted deviations).
    #[test]
    fn the_run_and_its_catalog_entry_agree_on_every_case() {
        use crate::accepted::{Loaded, parse};
        use crate::fingerprint::Prints;
        use rfm_ir::catalog::Verdict;
        let judge = |card: &mut RunScorecard,
                     loaded: Option<&Loaded>,
                     previous: Option<&rfm_ir::catalog::CatalogEntry>| {
            settle(card, loaded, |c| unevaluated(card_failures(c), c, previous));
            let entry = crate::catalog::entry(
                card,
                "d",
                None,
                &Prints::default(),
                &BTreeMap::new(),
                previous,
            );
            (card.result, entry.verdict, entry.not_evaluated.len())
        };
        let set = |card: &mut RunScorecard, gate: GateId, outcome: Option<GateOutcome>| {
            for g in card.gates.iter_mut().filter(|g| g.gate == gate) {
                g.outcome = outcome;
            }
        };
        // Every gate a run can evaluate without a deployment passes; G5 and the deployed paths
        // are not run (nothing was deployed).
        let base = || {
            let mut card = scorecard(identity(), &Results::default(), Vec::new(), BTreeMap::new());
            for gate in &mut card.gates {
                gate.outcome = match gate.gate {
                    GateId::G5 | GateId::Connector | GateId::LiveData => None,
                    _ if gate.mode == Some(DataMode::Live) => None,
                    _ => Some(GateOutcome::Pass),
                };
            }
            card
        };

        // Nothing deployed, no earlier entry: a pass.
        let mut card = base();
        assert_eq!(
            judge(&mut card, None, None),
            (RunResult::Passed, Verdict::Pass, 0)
        );

        // No rendered view of Tableau: G4c left unevaluated for want of an input. Passed, not
        // fully evaluated, never a pass; the entry lists the gate.
        let no_view = || Unevaluated {
            gate: GateId::G4c,
            mode: Some(DataMode::Fixture),
            cause: "noEvidence".into(),
            supply: SUPPLY_EVIDENCE.into(),
        };
        let mut card = base();
        card.unevaluated = vec![no_view()];
        assert_eq!(
            judge(&mut card, None, None),
            (
                RunResult::PassedNotFullyEvaluated,
                Verdict::NotFullyEvaluated,
                1
            )
        );
        assert!(!card.passed && card.failures.is_empty());
        assert!(pull_request(&card).contains("G4c (fixture) not evaluated; supply"));
        // A worksheet's tooltips uncompared for want of that view are not a failure besides;
        // uncompared with the view given (the hover missed), they are.
        let uncompared = |reason: &str| -> WorksheetScore {
            serde_json::from_value(serde_json::json!({
                "worksheet": "S", "planned": true, "dax": true, "g1": "pass",
                "tooltips": {"status": "notEvaluated", "compared": 0, "agreeing": 0,
                             "differing": 0, "hovered": 0, "reason": reason}
            }))
            .unwrap()
        };
        let mut card = base();
        card.unevaluated = vec![no_view()];
        card.worksheets = vec![uncompared("noEvidence")];
        assert_eq!(
            judge(&mut card, None, None).0,
            RunResult::PassedNotFullyEvaluated
        );
        let mut card = base();
        card.worksheets = vec![uncompared("hoverMissed")];
        assert_eq!(judge(&mut card, None, None).0, RunResult::Failed);
        assert!(card.failures[0].contains("tooltips were not evaluated (hoverMissed)"));
        // A failure still wins over it.
        let mut card = base();
        card.unevaluated = vec![no_view()];
        set(&mut card, GateId::G6, Some(GateOutcome::Fail));
        assert_eq!(
            judge(&mut card, None, None),
            (RunResult::Failed, Verdict::NotPassing, 0)
        );
        let deployed = {
            let mut card = base();
            set(&mut card, GateId::G5, Some(GateOutcome::Pass));
            judge(&mut card, None, None);
            crate::catalog::entry(&card, "d", None, &Prints::default(), &BTreeMap::new(), None)
        };
        assert_eq!(deployed.verdict, Verdict::Pass);

        // Nothing deployed, but the entry on main evaluated G5: not a pass, and the run fails.
        let mut card = base();
        let judged = judge(&mut card, None, Some(&deployed));
        assert_eq!(judged, (RunResult::Failed, Verdict::NotFullyEvaluated, 1));
        assert_eq!(
            card.failures,
            [
                "G5 (live) was not evaluated: a pass requires it (the catalog entry says \
              `notFullyEvaluated`)"
            ]
        );

        // G3 (a capture with no scenario) and the modules gate (no module checked) are not
        // required: not evaluable, they do not stop a pass, unless the entry on main evaluated
        // them, which the run's (base) entry did.
        let unjudged = |card: &mut RunScorecard| {
            for g in card.gates.iter_mut().filter(|g| {
                g.gate == GateId::Modules
                    || (g.gate == GateId::G3 && g.mode == Some(DataMode::Fixture))
            }) {
                g.outcome = Some(GateOutcome::NotEvaluable);
            }
        };
        let mut card = base();
        unjudged(&mut card);
        assert_eq!(
            judge(&mut card, None, None),
            (RunResult::Passed, Verdict::Pass, 0)
        );
        let mut card = base();
        unjudged(&mut card);
        set(&mut card, GateId::G5, Some(GateOutcome::Pass));
        assert_eq!(
            judge(&mut card, None, Some(&deployed)),
            (RunResult::Failed, Verdict::NotFullyEvaluated, 2)
        );

        // A required gate not evaluable (G1 judged some worksheets, not all; G4b on fixtures
        // without a capture).
        for (gate, mode) in [(GateId::G1, None), (GateId::G4b, Some(DataMode::Fixture))] {
            let mut card = base();
            for g in card
                .gates
                .iter_mut()
                .filter(|g| g.gate == gate && g.mode == mode)
            {
                g.outcome = Some(GateOutcome::NotEvaluable);
            }
            assert_eq!(
                judge(&mut card, None, None),
                (RunResult::Failed, Verdict::NotFullyEvaluated, 1),
                "{gate:?}"
            );
        }

        // G1 judged no worksheet: a failed check (`noneJudged`), not a gap; accepted by a person,
        // a pass with the deviation accepted on both sides.
        let none_judged = |card: &mut RunScorecard| {
            set(card, GateId::G1, Some(GateOutcome::Fail));
            card.failed_checks = vec![FailedCheck {
                gate: GateId::G1,
                mode: None,
                subject: WORKBOOK_SUBJECT.into(),
                check: NONE_JUDGED.into(),
                message: "none judged".into(),
                accepted: None,
            }];
        };
        let mut card = base();
        none_judged(&mut card);
        assert_eq!(
            judge(&mut card, None, None),
            (RunResult::Failed, Verdict::NotPassing, 0)
        );
        let loaded = Loaded {
            file: "apps/x/accepted-deviations.yaml".into(),
            source: "main".into(),
            commit: None,
            entries: parse(
                "version: 1\naccepted:\n  - gate: g1\n    subject: workbook\n    check: noneJudged\n    reason: a story\n    acceptedBy: A. Person\n",
            )
            .unwrap(),
            error: None,
        };
        let mut card = base();
        none_judged(&mut card);
        assert_eq!(
            judge(&mut card, Some(&loaded), None),
            (
                RunResult::PassedWithAcceptedDeviations,
                Verdict::PassWithAcceptedDeviations,
                0
            )
        );

        // The same, but a required gate left unevaluated besides: neither a pass.
        let mut card = base();
        none_judged(&mut card);
        set(&mut card, GateId::G6, None);
        assert_eq!(
            judge(&mut card, Some(&loaded), None),
            (RunResult::Failed, Verdict::NotFullyEvaluated, 1)
        );

        // Accepted deviations and a gate left unevaluated for want of an input: not fully
        // evaluated, which wins over the accepted pass.
        let mut card = base();
        none_judged(&mut card);
        card.unevaluated = vec![no_view()];
        assert_eq!(
            judge(&mut card, Some(&loaded), None),
            (
                RunResult::PassedNotFullyEvaluated,
                Verdict::NotFullyEvaluated,
                1
            )
        );
        // A failing gate besides an unevaluated one: the failure, not the gap, is reported.
        let mut card = base();
        set(&mut card, GateId::G6, Some(GateOutcome::Fail));
        set(&mut card, GateId::G0, None);
        assert_eq!(
            judge(&mut card, None, None),
            (RunResult::Failed, Verdict::NotPassing, 0)
        );
    }

    #[test]
    fn planless_tooltips_are_not_evaluated() {
        let mut input = tooltip_input();
        let sheet = &input.sheets[0];
        let name = sheet.name.clone();
        let (index, page, zone) = input.dashboards.iter().enumerate().find_map(|(index, page)| {
            let zone = page.zones.iter().find(|zone| {
                matches!(&zone.content, rfm_ir::app::ZoneRender::Sheet { sheet: id, .. } if id == &sheet.id)
            })?;
            Some((index, page, zone))
        }).expect("a zone draws the worksheet");
        let report = |status| -> G4cReport {
            serde_json::from_value(serde_json::json!({
                "app": input.app.package,
                "outcome": "pass",
                "evidence": {"status": "compared"},
                "dashboards": [],
                "tooltips": [{
                    "version": 3, "dashboard": page.name, "zone": zone.dom_id,
                    "worksheet": name, "tableauShows": "responsive", "status": status,
                    "compared": 1, "agreeing": 1, "differing": 0, "shapes": 1, "shapesSeen": 1,
                    "coverage": {"hovered": 1, "of": 1, "rule": "synthetic"}, "appShowsNone": false
                }]
            }))
            .unwrap()
        };
        let fixture_g4c = Some(report("agreeing"));
        let live_g4c = Some(report("switchedOff"));
        let sheet_plan = input.sheets[0].plan.take();
        let mut results = Results {
            input: Some(input),
            fixture_g4c,
            live_g4c,
            ..Results::default()
        };
        let assert_unscored = |results: &Results| {
            let score = tooltips(results, &name).unwrap();
            for line in [
                &score.line,
                score.fixture.as_ref().unwrap(),
                score.live.as_ref().unwrap(),
            ] {
                assert_eq!(line.status, TooltipsStatus::NotEvaluated);
                assert_eq!(line.reason.as_deref(), Some("noLayoutPlan"));
            }
        };
        assert_unscored(&results);

        let input = results.input.as_mut().unwrap();
        input.sheets[0].plan = sheet_plan;
        let page = &mut input.dashboards[index];
        page.page = Some(page.page_spec().unwrap());
        page.plan = None;
        assert_unscored(&results);
    }

    fn tooltip_input() -> AppInput {
        let mut input: AppInput =
            serde_json::from_str(include_str!("../../assemble/tests/golden/app-input.json"))
                .unwrap();
        input.sheets.truncate(1);
        input
    }

    #[test]
    fn a_failed_render_keeps_its_reason_on_planless_tooltip_lines() {
        use rfm_validate::gates::g4::{Render, TableauView, g4c};

        let mut input = tooltip_input();
        let sheet = &input.sheets[0];
        let name = sheet.name.clone();
        input.dashboards.retain(|page| page.zones.iter().any(|zone| {
            matches!(&zone.content, rfm_ir::app::ZoneRender::Sheet { sheet: id, .. } if id == &sheet.id)
        }));
        input.dashboards.truncate(1);
        let page = &mut input.dashboards[0];
        page.page = Some(page.page_spec().unwrap());
        page.plan = None;
        let render = Render {
            failure: Some("the browser failed to start".to_owned()),
            ..Render::default()
        };
        let failed = g4c(&input, &render, &TableauView::absent());
        let missing: G4cReport = serde_json::from_value(serde_json::json!({
            "app": input.app.package,
            "outcome": "notEvaluable",
            "notEvaluable": {"reason": "noLayoutPlan", "message": "the page has no layout plan"},
            "evidence": {"status": "compared"},
            "dashboards": []
        }))
        .unwrap();
        let mut results = Results {
            input: Some(input),
            fixture_g4c: Some(failed),
            live_g4c: Some(missing),
            ..Results::default()
        };

        let assert_failure = |results: &Results| {
            let score = tooltips(results, &name).unwrap();
            assert_eq!(score.line.status, TooltipsStatus::NotEvaluated);
            assert_eq!(score.line.reason.as_deref(), Some("noRender"));
            assert_eq!(
                score.line.detail.as_deref(),
                Some("the browser failed to start")
            );
            assert_eq!(score.live.unwrap().reason.as_deref(), Some("noLayoutPlan"));
        };
        assert_failure(&results);
        results.input.as_mut().unwrap().sheets[0].plan = None;
        assert_failure(&results);
    }

    #[test]
    fn planless_tooltips_are_named_in_the_run_failure_list() {
        let mut card = scorecard(identity(), &Results::default(), Vec::new(), BTreeMap::new());
        card.worksheets = vec![
            serde_json::from_value(serde_json::json!({
                "worksheet": "S", "planned": true, "dax": true,
                "tooltips": {"status": "notEvaluated", "compared": 0, "agreeing": 0,
                             "differing": 0, "hovered": 0, "reason": "noLayoutPlan"}
            }))
            .unwrap(),
        ];
        card.unevaluated = vec![Unevaluated {
            gate: GateId::G4c,
            mode: Some(DataMode::Fixture),
            cause: "noEvidence".into(),
            supply: SUPPLY_EVIDENCE.into(),
        }];
        let failures = unevaluated(Vec::new(), &card, None);
        assert!(
            failures
                .iter()
                .any(|line| line.contains("tooltips were not evaluated (noLayoutPlan)")),
            "{failures:?}"
        );
    }

    #[test]
    fn planless_coverage_counts_no_layout_plan_by_name() {
        use rfm_validate::gates::g4::{DashboardRender, Render, TableauView, g4b};

        let capture: rfm_ir::oracle::OracleCapture =
            serde_json::from_str(include_str!("../../assemble/tests/golden/capture.json")).unwrap();
        let mut input = tooltip_input();
        input.dashboards.truncate(1);
        let page = &mut input.dashboards[0];
        page.page = Some(page.page_spec().unwrap());
        page.plan = None;
        let render = Render {
            dashboards: vec![DashboardRender {
                dom_id: page.dom_id.clone(),
                settled: true,
                ..DashboardRender::default()
            }],
            ..Render::default()
        };
        let b = g4b(&input, Some(&capture), &TableauView::absent(), &render);
        assert_eq!(g4b_coverage(&b).not_evaluable.get("noLayoutPlan"), Some(&2));
    }

    pub(crate) fn undecided_outline() -> Unevaluated {
        let a = serde_json::from_value(serde_json::json!({
            "app":"test", "outcome":"notEvaluable", "worksheets":[{
                "worksheet":"map", "chart":"map", "outcome":"notEvaluable", "disagreements":[],
                "paintedOutlines":[{
                    "layer":0, "dashboard":"Overview", "outcome":"notEvaluable",
                    "expected":1, "rendered":1, "matched":0, "details":["outline evidence"]
                }]
            }]
        }))
        .unwrap();
        let b = serde_json::from_value(
            serde_json::json!({"app":"test","outcome":"pass","dashboards":[]}),
        )
        .unwrap();
        left_unevaluated(&Results {
            fixture: Some((a, b)),
            ..Results::default()
        })
        .remove(0)
    }

    #[test]
    fn undecided_outline_stderr_points_to_the_reasons() {
        assert_eq!(
            unevaluated_line(&[undecided_outline()]).unwrap(),
            "not fully evaluated: G4a (fixture) not evaluated; the painted outline is undecided; \
             see the reasons in G4a"
        );
    }

    #[test]
    fn undecided_outline_scorecard_does_not_ask_for_input() {
        let mut card = scorecard(identity(), &Results::default(), Vec::new(), BTreeMap::new());
        card.result = RunResult::PassedNotFullyEvaluated;
        card.unevaluated = vec![undecided_outline()];
        let text = pull_request(&card);
        assert!(
            text.contains("(1 gates not evaluated, listed below; not a pass)"),
            "{}",
            text.lines().nth(2).unwrap()
        );
        assert!(text.contains("the painted outline is undecided; see the reasons in G4a"));
    }

    #[test]
    fn fixture_outlines_can_fail_a_run_while_live_coordinates_stay_held() {
        let b: G4bReport = serde_json::from_value(
            serde_json::json!({"app":"test","outcome":"pass","dashboards":[]}),
        )
        .unwrap();
        let d: LiveDataReport =
            serde_json::from_value(serde_json::json!({"app":"test","outcome":"pass","queries":[]}))
                .unwrap();
        let a = |outcome, outline, live| {
            serde_json::from_value(serde_json::json!({
                "app":"test", "outcome":outcome, "worksheets":[{
                    "worksheet":"map", "chart":"map", "outcome":outcome, "disagreements":[],
                    "data": if live { serde_json::json!([{
                        "layer":0, "outcome":"notEvaluable", "expected":1, "rendered":1,
                        "fields":["latitude","longitude"],
                        "notEvaluable":{"reason":"generatedCoordinateNotCompared","message":"held"}
                    }]) } else { serde_json::json!([]) },
                    "paintedOutlines":[{
                        "layer":0, "dashboard":"Overview", "outcome":outline,
                        "expected":1, "rendered":1, "matched":usize::from(outline == "pass"),
                        "details":["outline evidence"]
                    }]
                }]
            }))
            .unwrap()
        };
        for (fixture, live, expected) in [
            ("pass", "pass", RunResult::PassedNotFullyEvaluated),
            ("fail", "pass", RunResult::Failed),
            ("notEvaluable", "pass", RunResult::Failed),
            ("pass", "fail", RunResult::Failed),
            ("pass", "notEvaluable", RunResult::Failed),
        ] {
            let live_sheet = if live == "pass" {
                "notEvaluable"
            } else {
                "fail"
            };
            let results = Results {
                data: Some(DataOutcome {
                    geographic: BTreeMap::new(),
                    model: "test".into(),
                    model_id: None,
                    steps: vec![],
                    sheets: vec![crate::data::tests::sheet_with_fused(
                        "map",
                        GateOutcome::Pass,
                        &[],
                    )],
                    g0: Some(GateOutcome::Pass),
                    queries: Default::default(),
                    plan: serde_json::from_value(serde_json::json!({"workbook":"wb:w"})).unwrap(),
                    capture: "capture.json".into(),
                    key: "key".into(),
                    artifacts: BTreeMap::new(),
                    unheld_dates: vec![],
                    items: Default::default(),
                    prints: Default::default(),
                }),
                input: Some(tooltip_input()),
                g6: Some(G6Report {
                    app: "test".into(),
                    outcome: GateOutcome::Pass,
                    steps: vec![],
                    sheets: vec![],
                }),
                fixture: Some((a(fixture, fixture, false), b.clone())),
                live: Some((a(live_sheet, live, true), b.clone(), d.clone())),
                ..Results::default()
            };
            let mut card = scorecard(identity(), &results, Vec::new(), BTreeMap::new());
            // The synthetic gate reports supply no worksheet queries or tooltip evidence.
            card.worksheets.clear();
            card.dashboards.clear();
            settle(&mut card, None, |card| failures(card, &results));
            assert_eq!(
                result_of(&card),
                expected,
                "{fixture}/{live}: {:?}",
                card.failures
            );
            assert!(!card.passed);
            if fixture == "notEvaluable" {
                assert_eq!(
                    card.failures,
                    [
                        "G4a (fixture) was not evaluated: a pass requires it (the catalog entry says `notFullyEvaluated`)"
                    ]
                );
            }
            assert!(card.unevaluated.iter().any(|u| {
                u.mode == Some(DataMode::Live) && u.cause == COORDINATES_NOT_COMPARED
            }));
            for (mode, outline) in [(DataMode::Fixture, fixture), (DataMode::Live, live)] {
                assert_eq!(
                    card.failed_checks.iter().any(|c| {
                        c.gate == GateId::G4a && c.mode == Some(mode) && c.check == "paintedOutline"
                    }),
                    outline == "fail",
                    "{mode:?} {outline}"
                );
                assert_eq!(
                    card.unevaluated.iter().any(|u| {
                        u.gate == GateId::G4a
                            && u.mode == Some(mode)
                            && u.cause == "paintedOutlineUndecided"
                    }),
                    outline == "notEvaluable",
                    "{mode:?} {outline}"
                );
            }
        }
    }

    #[test]
    fn either_live_coordinate_hold_prevents_a_pass() {
        use rfm_ir::reach::{AppWorksheet, Migrated, Reach};

        let reason = serde_json::json!({
            "reason": "generatedCoordinateNotCompared",
            "message": "Generated coordinate numbers were not compared ([geo].[lat], [geo].[lon]): 21 marks matched."
        });
        for gate in [GateId::G4a, GateId::LiveData] {
            let a_is_held = gate == GateId::G4a;
            let outcome = |held| if held { "notEvaluable" } else { "pass" };
            let a = serde_json::from_value(serde_json::json!({
                "app":"test", "outcome":outcome(a_is_held), "worksheets":[{
                    "worksheet":"map", "chart":"map", "outcome":outcome(a_is_held),
                    "notEvaluable":a_is_held.then_some(&reason),
                    "disagreements":[], "data":[]
                }]
            }))
            .unwrap();
            let b = serde_json::from_value(serde_json::json!({
                "app":"test", "outcome":"pass", "dashboards":[]
            }))
            .unwrap();
            let d = serde_json::from_value(serde_json::json!({
                "app":"test", "outcome":outcome(!a_is_held), "queries":[{
                    "query":"map", "outcome":outcome(!a_is_held),
                    "notEvaluable":(!a_is_held).then_some(&reason),
                    "rows":1, "expectedRows":1, "fields":[]
                }]
            }))
            .unwrap();
            let results = Results {
                live: Some((a, b, d)),
                ..Results::default()
            };
            let mut card = scorecard(identity(), &results, Vec::new(), BTreeMap::new());
            assert!(
                card.unevaluated
                    .iter()
                    .any(|u| u.gate == gate && u.cause == "generatedCoordinateNotCompared"),
                "{gate:?} lost the coordinate hold"
            );
            card.worksheets = vec![
                serde_json::from_value(serde_json::json!({
                    "worksheet":"map", "planned":true, "dax":true, "g1":"pass",
                    "paintedOutlinesLive":[{
                        "layer":0, "outcome": if a_is_held { "fail" } else { "pass" },
                        "expected":21, "rendered":21, "matched": if a_is_held { 20 } else { 21 }
                    }]
                }))
                .unwrap(),
            ];
            card.migrated = Some(Migrated {
                worksheets: vec![AppWorksheet {
                    name: "map".into(),
                    reach: vec![Reach::Dashboard],
                }],
                planned: 1,
                plan_worksheets: 1,
                plan_planned: 1,
                app_complete: true,
                causes: BTreeMap::new(),
            });
            let held = std::mem::take(&mut card.unevaluated);
            settle(&mut card, None, |_| Vec::new());
            assert!(crate::portfolio::Wholly::of(&card).unwrap().proven);
            card.unevaluated = held;
            settle(&mut card, None, |_| Vec::new());
            assert_eq!(card.result, RunResult::PassedNotFullyEvaluated);
            assert_eq!(result_of(&card), RunResult::PassedNotFullyEvaluated);
            assert!(!card.passed && !crate::portfolio::Wholly::of(&card).unwrap().proven);
            let page = crate::page::render(&card);
            assert!(page.contains("G4a painted outline (live, layer 0):"));
            assert!(page.contains("not equality with Tableau"));
            for detail in [
                "Generated coordinate numbers were not compared",
                "[geo].[lat]",
                "[geo].[lon]",
                "21 marks matched",
            ] {
                assert!(page.contains(detail), "{detail}");
            }
            assert!(
                serde_json::to_string(&card)
                    .unwrap()
                    .contains("generatedCoordinateNotCompared")
            );
            assert!(!page.contains("supply a separate check"));
            assert!(page.contains("see the separate G4a painted outline result"));
            card.failed_checks = vec![FailedCheck {
                gate: GateId::G5,
                mode: None,
                subject: "Board".into(),
                check: "idleLoad".into(),
                message: "over the ceiling".into(),
                accepted: None,
            }];
            let loaded = accepted::Loaded {
                file: "apps/x/accepted-deviations.yaml".into(),
                source: "main".into(),
                commit: None,
                entries: accepted::parse(
                    "version: 1\naccepted:\n  - gate: g5\n    subject: Board\n    check: idleLoad\n    reason: cold start\n    acceptedBy: A. Person\n",
                )
                .unwrap(),
                error: None,
            };
            settle(&mut card, Some(&loaded), |_| Vec::new());
            assert!(card.failed_checks[0].accepted.is_some());
            assert_eq!(card.result, RunResult::PassedNotFullyEvaluated);
            settle(&mut card, None, |_| vec!["a business value differs".into()]);
            assert_eq!(card.result, RunResult::Failed);
        }
    }

    #[test]
    fn g4c_without_a_readable_rendered_view_is_left_unevaluated_for_want_of_an_input() {
        let report = |status: &str| -> G4cReport {
            serde_json::from_value(serde_json::json!({
                "app": "a", "outcome": "pass", "evidence": {"status": status}, "dashboards": []
            }))
            .unwrap()
        };
        let mut results = Results {
            fixture_g4c: Some(report("absent")),
            live_g4c: Some(report("compared")),
            ..Results::default()
        };
        let left = left_unevaluated(&results);
        assert_eq!(
            left.iter()
                .map(|u| (u.gate, u.mode, u.cause.as_str()))
                .collect::<Vec<_>>(),
            [(GateId::G4c, Some(DataMode::Fixture), "noEvidence")]
        );
        let card = scorecard(identity(), &results, Vec::new(), BTreeMap::new());
        assert_eq!(card.unevaluated, left);
        assert_eq!(
            unevaluated_line(&card.unevaluated).unwrap(),
            format!("not fully evaluated: G4c (fixture) not evaluated; supply {SUPPLY_EVIDENCE}")
        );
        results.fixture_g4c = Some(report("failed"));
        assert_eq!(left_unevaluated(&results)[0].cause, "evidenceUnreadable");
        results.fixture_g4c = Some(report("compared"));
        assert!(left_unevaluated(&results).is_empty());
    }

    /// Results whose app reads an input, with `g3` in both modes.
    fn reading_an_input(g3: impl Fn(DataMode) -> G3Report) -> Results {
        use crate::data::{DataOutcome, DataSheet};
        use rfm_ir::plan::{
            ModuleInput, ModuleStatus, ParameterEffectKind, QueryModule, WorksheetPlan,
        };
        Results {
            data: Some(DataOutcome {
                geographic: BTreeMap::new(),
                model: "m".into(),
                model_id: None,
                steps: vec![],
                sheets: vec![DataSheet {
                    name: "A".into(),
                    planned: true,
                    blockers: vec![],
                    warnings: vec![],
                    rows: None,
                    median_warm_ms: None,
                    g1: Some(GateOutcome::Pass),
                    error: None,
                    cause: None,
                    detail: None,
                    fused_failure: None,
                    fused_detail: None,
                    evidence: None,
                    domains: vec![],
                    clock_matched_earlier: None,
                }],
                g0: Some(GateOutcome::Pass),
                queries: Default::default(),
                plan: rfm_ir::plan::DataPlan {
                    workbook: rfm_ir::NodeId::root(rfm_ir::workbook::kind::WORKBOOK, "w"),
                    designs: vec![],
                    inputs: vec![],
                    worksheets: vec![WorksheetPlan {
                        worksheet: rfm_ir::NodeId::root(rfm_ir::workbook::kind::WORKBOOK, "A"),
                        name: "A".into(),
                        datasource: None,
                        query: None,
                        nothing: None,
                        blockers: vec![],
                        parameters: vec![],
                        module: Some(QueryModule {
                            status: ModuleStatus::Complete,
                            inputs: vec![ModuleInput {
                                input: "p".into(),
                                effect: ParameterEffectKind::Literal,
                            }],
                            variants: vec![],
                        }),
                        controls: vec![],
                        guards: vec![],
                        totals: vec![],
                        warnings: vec![],
                        order_values_left_out: vec![],
                        finishing: None,
                    }],
                    fused: vec![],
                    requests: vec![],
                    unserved_actions: vec![],
                    actions: vec![],
                    highlights: vec![],
                    highlighters: vec![],
                },
                capture: "c.json".into(),
                key: "k".into(),
                artifacts: BTreeMap::new(),
                unheld_dates: vec![],
                items: Default::default(),
                prints: Default::default(),
            }),
            g3_fixture: Some(g3(DataMode::Fixture)),
            g3_live: Some(g3(DataMode::Live)),
            ..Results::default()
        }
    }

    fn g3_scenario(
        id: &str,
        outcome: GateOutcome,
        failure: Option<&str>,
    ) -> rfm_ir::gates::G3Scenario {
        rfm_ir::gates::G3Scenario {
            scenario: id.into(),
            dashboard: "D".into(),
            changed: vec![],
            clicked: vec![],
            outcome,
            failure: failure.map(Into::into),
            settle_ms: None,
            sheets: vec![],
        }
    }

    fn g3_report(mode: DataMode, scenarios: Vec<rfm_ir::gates::G3Scenario>) -> G3Report {
        let outcome = if scenarios.iter().any(|s| s.outcome == GateOutcome::Pass) {
            GateOutcome::Pass
        } else {
            GateOutcome::NotEvaluable
        };
        G3Report {
            app: "app".into(),
            mode,
            outcome,
            not_evaluable: (outcome == GateOutcome::NotEvaluable).then(|| {
                rfm_ir::gates::AppNotEvaluable {
                    reason: rfm_ir::gates::AppNotEvaluableReason::NoReference,
                    message: "no scenario could be checked on any sheet".into(),
                }
            }),
            scenarios,
            at_saved_state: vec![],
            not_scenarios: vec![],
        }
    }

    #[test]
    fn g3_with_no_scenario_that_changes_an_input_is_left_unevaluated() {
        let results = reading_an_input(|mode| g3_report(mode, vec![]));
        let left = left_unevaluated(&results);
        assert_eq!(
            left.iter()
                .map(|u| (u.gate, u.mode, u.cause.as_str(), u.supply.as_str()))
                .collect::<Vec<_>>(),
            [
                (
                    GateId::G3,
                    Some(DataMode::Fixture),
                    "noScenario",
                    SUPPLY_SCENARIOS
                ),
                (
                    GateId::G3,
                    Some(DataMode::Live),
                    "noScenario",
                    SUPPLY_SCENARIOS
                ),
            ]
        );
        // The card lists it, which makes a run without failures "passed, not fully evaluated"
        // (exit 5); G3 not evaluable is not a failure.
        let card = scorecard(identity(), &results, Vec::new(), BTreeMap::new());
        assert_eq!(card.unevaluated, left);
        assert!(
            !card.failures.iter().any(|f| f.contains("G3")),
            "{:?}",
            card.failures
        );
    }

    #[test]
    fn g3_that_could_judge_none_of_the_capture_s_scenarios_is_left_unevaluated_with_each_cause() {
        let no_mark = format!("{} `Map`", rfm_ir::oracle::NO_MARK_SELECTED);
        let results = reading_an_input(|mode| {
            g3_report(
                mode,
                vec![
                    g3_scenario("b", GateOutcome::NotEvaluable, Some(&no_mark)),
                    g3_scenario("a", GateOutcome::NotEvaluable, Some("a story-only sheet")),
                    // The same scenario on another dashboard is listed once.
                    g3_scenario("b", GateOutcome::NotEvaluable, Some(&no_mark)),
                ],
            )
        });
        let left = left_unevaluated(&results);
        assert_eq!(left.len(), 2);
        assert!(
            left.iter()
                .all(|u| u.gate == GateId::G3 && u.cause == "noScenarioJudged")
        );
        let supply = &left[0].supply;
        assert!(
            supply.contains(&format!("(`a`: a story-only sheet; `b`: {no_mark})")),
            "{supply}"
        );
        // A retake is asked for only where the capture reports no mark selected.
        assert!(
            supply.contains("retake the capture of `b` with"),
            "{supply}"
        );
        assert!(!supply.contains("`a`, `b`"), "{supply}");
        // The card lists it, which makes a run without failures "passed, not fully evaluated"
        // (exit 5); G3 not evaluable is not a failure.
        let card = scorecard(identity(), &results, Vec::new(), BTreeMap::new());
        assert_eq!(card.unevaluated, left);
        assert!(
            !card.failures.iter().any(|f| f.contains("G3")),
            "{:?}",
            card.failures
        );

        let results = reading_an_input(|mode| {
            g3_report(
                mode,
                vec![g3_scenario(
                    "a",
                    GateOutcome::NotEvaluable,
                    Some("a story-only sheet"),
                )],
            )
        });
        assert!(!left_unevaluated(&results)[0].supply.contains("retake"));
    }

    #[test]
    fn g3_that_judged_a_scenario_and_passed_is_evaluated() {
        let results = reading_an_input(|mode| {
            g3_report(
                mode,
                vec![
                    g3_scenario("a", GateOutcome::Pass, None),
                    g3_scenario("b", GateOutcome::NotEvaluable, Some("a story-only sheet")),
                ],
            )
        });
        assert!(left_unevaluated(&results).is_empty());
    }

    #[test]
    fn the_g3_card_counts_filter_scenarios_driven_and_those_left_at_the_saved_state() {
        use rfm_ir::gates::{G3Check, G3Expected, G3Finding, G3Scenario, G3Sheet};
        let sheet = |name: &str, outcome, findings: Vec<G3Finding>, values| G3Sheet {
            worksheet: name.into(),
            query: name.to_lowercase(),
            affected: true,
            expected: G3Expected::Query {
                text: "EVALUATE x".into(),
            },
            outcome,
            issued: vec!["EVALUATE x".into()],
            values,
            values_reason: None,
            values_evidence: None,
            highlight: None,
            highlight_reason: None,
            highlight_null_axis: None,
            findings,
        };
        let scenario = |id: &str, outcome, sheets| G3Scenario {
            scenario: id.into(),
            dashboard: "D".into(),
            changed: vec!["[Region] filter".into()],
            clicked: Vec::new(),
            outcome,
            failure: None,
            settle_ms: None,
            sheets,
        };
        let report = G3Report {
            app: "app".into(),
            mode: DataMode::Live,
            outcome: GateOutcome::Fail,
            not_evaluable: None,
            scenarios: vec![
                scenario(
                    "region-west",
                    GateOutcome::Pass,
                    vec![sheet(
                        "A",
                        GateOutcome::Pass,
                        vec![],
                        Some(GateOutcome::Pass),
                    )],
                ),
                scenario(
                    "region-east",
                    GateOutcome::Fail,
                    vec![sheet(
                        "A",
                        GateOutcome::Fail,
                        vec![G3Finding {
                            check: G3Check::Values,
                            message: "rows differ".into(),
                        }],
                        Some(GateOutcome::Fail),
                    )],
                ),
                scenario(
                    "context",
                    GateOutcome::NotEvaluable,
                    vec![sheet(
                        "A",
                        GateOutcome::NotEvaluable,
                        vec![],
                        Some(GateOutcome::NotEvaluable),
                    )],
                ),
            ],
            at_saved_state: vec!["set-and-clear".into()],
            not_scenarios: vec![rfm_ir::gates::G3NotScenario {
                scenario: "select-null".into(),
                cause: rfm_ir::oracle::FailureReason::NoMatch,
                step: 0,
                message: "matched no mark".into(),
            }],
        };
        let coverage = g3_coverage(&report);
        assert_eq!(coverage.scenarios, Some(Tally { pass: 1, of: 2 }));
        assert_eq!(
            coverage.not_evaluable,
            BTreeMap::from([
                ("atSavedState".to_owned(), 1),
                ("notAScenario:noMatch".to_owned(), 1),
                ("scenarioNotKnown".to_owned(), 1),
                ("valuesNotJudged".to_owned(), 1),
            ])
        );
        assert_eq!(coverage.issues, BTreeMap::from([("values".to_owned(), 1)]));
    }

    #[test]
    fn the_strength_of_a_pass_is_the_strongest_judged_state() {
        use crate::data::DataSheet;
        use rfm_ir::gates::{G3Expected, G3Scenario, G3Sheet, Strength};
        let evidence = |strength, trivial| Evidence { strength, trivial };
        let data = |g1, evidence| DataSheet {
            name: "A".into(),
            planned: true,
            blockers: vec![],
            warnings: vec![],
            rows: None,
            median_warm_ms: None,
            g1: Some(g1),
            error: None,
            cause: None,
            detail: None,
            fused_failure: None,
            fused_detail: None,
            evidence,
            domains: vec![],
            clock_matched_earlier: None,
        };
        let sheet = |name: &str, values, values_evidence| G3Sheet {
            worksheet: name.into(),
            query: name.to_lowercase(),
            affected: true,
            expected: G3Expected::Query {
                text: "EVALUATE x".into(),
            },
            outcome: GateOutcome::Pass,
            issued: vec![],
            values: Some(values),
            values_reason: None,
            values_evidence: Some(values_evidence),
            highlight: None,
            highlight_reason: None,
            highlight_null_axis: None,
            findings: vec![],
        };
        let report = |sheets| G3Report {
            app: "app".into(),
            mode: DataMode::Live,
            outcome: GateOutcome::Fail,
            not_evaluable: None,
            scenarios: vec![G3Scenario {
                scenario: "region-west".into(),
                dashboard: "D".into(),
                changed: vec![],
                clicked: vec![],
                outcome: GateOutcome::Pass,
                failure: None,
                settle_ms: None,
                sheets,
            }],
            at_saved_state: vec![],
            not_scenarios: vec![],
        };
        let trivial = evidence(Strength::Constant, true);
        let constant = evidence(Strength::Constant, false);
        let varying = evidence(Strength::Varying, false);
        let saved = data(GateOutcome::Pass, Some(trivial));
        assert_eq!(g1_evidence(Some(&saved), None, "A"), Some(trivial));
        // A scenario where a measure varies upgrades the pass; one that failed, or another
        // worksheet's, does not.
        let live = report(vec![
            sheet("A", GateOutcome::Fail, varying),
            sheet("B", GateOutcome::Pass, varying),
            sheet("A", GateOutcome::Pass, constant),
        ]);
        assert_eq!(g1_evidence(Some(&saved), Some(&live), "A"), Some(constant));
        let live = report(vec![sheet("A", GateOutcome::Pass, varying)]);
        assert_eq!(g1_evidence(Some(&saved), Some(&live), "A"), Some(varying));
        // The saved state decides whether there is a pass at all, and whether it was recorded.
        let failed = data(GateOutcome::Fail, Some(trivial));
        assert_eq!(g1_evidence(Some(&failed), Some(&live), "A"), None);
        let unrecorded = data(GateOutcome::Pass, None);
        assert_eq!(g1_evidence(Some(&unrecorded), Some(&live), "A"), None);
    }

    #[test]
    fn a_module_not_run_is_not_evaluable_whatever_its_states() {
        let module = |agree, failure: Option<&str>, not_run: Option<&str>| {
            rfm_ir::gates::ModuleConformance {
                query: "trend".into(),
                worksheet: "ws:Trend".into(),
                file: "packages/frontend/src/queries/trend.ts".into(),
                changed_by_hand: false,
                states: 45,
                agree,
                differences: vec![],
                failure: failure.map(Into::into),
                not_run: not_run.map(Into::into),
                left_out: None,
            }
        };
        // A placeholder's module: its 45 states are counted, none is run.
        let placeholder = Some("the sheet is a placeholder (measureValues) and issues no query");
        assert_eq!(
            conformance_outcome(&module(0, None, placeholder)),
            GateOutcome::NotEvaluable
        );
        assert_eq!(
            conformance_outcome(&module(0, Some("does not load"), None)),
            GateOutcome::Fail
        );
        assert_eq!(
            conformance_outcome(&module(44, None, None)),
            GateOutcome::Fail
        );
        assert_eq!(
            conformance_outcome(&module(45, None, None)),
            GateOutcome::Pass
        );
    }

    #[test]
    fn a_partial_module_fails_the_modules_gate_once_per_unserved_condition() {
        use crate::accepted::{Loaded, parse};
        use crate::data::{DataOutcome, DataSheet};
        use rfm_ir::plan::{ModuleStatus, QueryModule, QueryVariant, WorksheetPlan};
        let worksheet = |name: &str, module| WorksheetPlan {
            worksheet: rfm_ir::NodeId::root(rfm_ir::workbook::kind::WORKBOOK, name),
            name: name.into(),
            finishing: None,
            datasource: None,
            query: None,
            nothing: None,
            blockers: vec![],
            parameters: vec![],
            module: Some(module),
            controls: vec![],
            guards: vec![],
            totals: vec![],
            warnings: vec![],
            order_values_left_out: vec![],
        };
        let partial = QueryModule {
            status: ModuleStatus::Partial,
            inputs: vec![],
            variants: vec![QueryVariant::Unserved {
                when: vec![],
                constructs: vec!["tableCalculation".into()],
            }],
        };
        let complete = QueryModule {
            status: ModuleStatus::Complete,
            inputs: vec![],
            variants: vec![],
        };
        let sheet = |name: &str| DataSheet {
            name: name.into(),
            planned: true,
            blockers: vec![],
            warnings: vec![],
            rows: None,
            median_warm_ms: None,
            g1: Some(GateOutcome::Pass),
            error: None,
            cause: None,
            detail: None,
            fused_failure: None,
            fused_detail: None,
            evidence: None,
            domains: vec![],
            clock_matched_earlier: None,
        };
        let g3 = |mode| G3Report {
            app: "app".into(),
            mode,
            outcome: GateOutcome::NotEvaluable,
            not_evaluable: Some(rfm_ir::gates::AppNotEvaluable {
                reason: rfm_ir::gates::AppNotEvaluableReason::NoReference,
                message: "no captured scenario changes an input of the app".into(),
            }),
            scenarios: vec![],
            at_saved_state: vec![],
            not_scenarios: vec![],
        };
        let results = Results {
            data: Some(DataOutcome {
                geographic: BTreeMap::new(),
                model: "m".into(),
                model_id: None,
                steps: vec![],
                sheets: vec![sheet("A"), sheet("B")],
                g0: Some(GateOutcome::Pass),
                queries: Default::default(),
                plan: rfm_ir::plan::DataPlan {
                    workbook: rfm_ir::NodeId::root(rfm_ir::workbook::kind::WORKBOOK, "w"),
                    designs: vec![],
                    inputs: vec![],
                    // A hidden worksheet's partial module is not the app's.
                    worksheets: vec![
                        worksheet("A", partial.clone()),
                        worksheet("B", complete),
                        worksheet("Hidden", partial),
                    ],
                    fused: vec![],
                    requests: vec![],
                    unserved_actions: vec![],
                    actions: vec![],
                    highlights: vec![],
                    highlighters: vec![],
                },
                capture: "c.json".into(),
                key: "k".into(),
                artifacts: BTreeMap::new(),
                unheld_dates: vec![],
                items: Default::default(),
                prints: Default::default(),
            }),
            g3_fixture: Some(g3(DataMode::Fixture)),
            g3_live: Some(g3(DataMode::Live)),
            ..Results::default()
        };
        let checks = failed_checks(&results);
        assert_eq!(
            checks
                .iter()
                .map(|c| (c.gate, c.subject.as_str(), c.check.as_str()))
                .collect::<Vec<_>>(),
            [(GateId::Modules, "A", "module:otherwise")]
        );
        assert!(checks[0].message.contains("tableCalculation"));

        let card = scorecard(identity(), &results, Vec::new(), BTreeMap::new());
        let modules = card
            .gates
            .iter()
            .find(|g| g.gate == GateId::Modules)
            .unwrap();
        assert_eq!(modules.outcome, Some(GateOutcome::Fail));
        assert_eq!(modules.passing, Some(Tally { pass: 1, of: 2 }));
        for mode in [DataMode::Fixture, DataMode::Live] {
            let g3 = card
                .gates
                .iter()
                .find(|g| g.gate == GateId::G3 && g.mode == Some(mode))
                .unwrap();
            assert_eq!(g3.outcome, Some(GateOutcome::NotEvaluable));
            assert_eq!(
                g3.reason.as_deref(),
                Some("no captured scenario changes an input of the app")
            );
        }
        assert!(
            card.failures
                .contains(&"Modules fails: A module:otherwise".to_owned()),
            "{:?}",
            card.failures
        );

        // A person may accept the unserved condition; once the module serves it, the entry is
        // stale.
        let entry = "version: 1\naccepted:\n  - gate: modules\n    subject: A\n    check: module:otherwise\n    reason: a table calculation Tableau draws on its own\n    acceptedBy: A. Person\n";
        let loaded = Loaded {
            file: "apps/x/accepted-deviations.yaml".into(),
            source: "main".into(),
            commit: None,
            entries: parse(entry).unwrap(),
            error: None,
        };
        let mut card = scorecard(identity(), &results, Vec::new(), BTreeMap::new());
        settle(&mut card, Some(&loaded), card_failures);
        assert!(card.failed_checks.iter().all(|c| c.accepted.is_some()));
        let mut served = results;
        let data = served.data.as_mut().unwrap();
        data.plan.worksheets[0].module = data.plan.worksheets[1].module.clone();
        let mut card = scorecard(identity(), &served, Vec::new(), BTreeMap::new());
        settle(&mut card, Some(&loaded), card_failures);
        assert_eq!(card.accepted_deviations.as_ref().unwrap().stale.len(), 1);
    }

    #[test]
    fn failed_checks_name_what_failed_by_gate_mode_subject_and_check() {
        use rfm_ir::gates::{G6Step, G6StepKind};
        let results = Results {
            g6: Some(G6Report {
                app: "app".into(),
                outcome: GateOutcome::Fail,
                steps: vec![
                    G6Step {
                        step: G6StepKind::Lint,
                        outcome: GateOutcome::Fail,
                        exit_code: Some(1),
                        errors: vec!["a".into(), "b".into()],
                        warnings: vec![],
                        advisories: vec![],
                        retried: vec![],
                        threw: Vec::new(),
                        not_evaluable: None,
                    },
                    G6Step {
                        step: G6StepKind::Build,
                        outcome: GateOutcome::Pass,
                        exit_code: Some(0),
                        errors: vec![],
                        warnings: vec![],
                        advisories: vec![],
                        retried: vec![],
                        threw: Vec::new(),
                        not_evaluable: None,
                    },
                ],
                sheets: vec![],
            }),
            connector_failures: vec![FailedCheck {
                gate: GateId::Connector,
                mode: None,
                subject: "session".into(),
                check: "exchange".into(),
                message: "refused".into(),
                accepted: None,
            }],
            ..Results::default()
        };
        let checks = failed_checks(&results);
        let keys: Vec<(GateId, &str, &str)> = checks
            .iter()
            .map(|c| (c.gate, c.subject.as_str(), c.check.as_str()))
            .collect();
        assert_eq!(
            keys,
            [
                (GateId::G6, "app", "lint"),
                (GateId::Connector, "session", "exchange")
            ]
        );
        assert_eq!(checks[0].message, "lint failed with 2 errors");
    }

    #[test]
    fn the_pull_request_lists_conflicts_and_the_apps_a_library_change_affects() {
        let mut card = scorecard(identity(), &Results::default(), Vec::new(), BTreeMap::new());
        card.fleet = Some(FleetSummary {
            branch: "migrate/orders".into(),
            commit: None,
            app_dir: "apps/orders".into(),
            catalog: "catalog/orders.yaml".into(),
            checks: BTreeMap::new(),
            checked: Some(CheckScope::All {
                reason: "the component library changed".into(),
            }),
            regeneration: Some(rfm_ir::gates::Regeneration {
                method: MergeMethod::ThreeWay,
                baseline: "new".into(),
                previous_baseline: Some("old".into()),
                hand_edits: true,
                changed_by_hand: vec!["src/a.ts".into(), "src/b.ts".into()],
                conflicts: vec![rfm_ir::gates::MergeConflict {
                    path: "src/a.ts".into(),
                    kind: ConflictKind::Content,
                }],
            }),
            library: Some(rfm_ir::gates::LibraryChange {
                changed: true,
                from: Some("t1".into()),
                to: "t2".into(),
                affected: vec!["other".into()],
            }),
            landed: Some(LandedGates {
                gates: vec![GateCard {
                    gate: GateId::G4a,
                    mode: Some(DataMode::Fixture),
                    outcome: Some(GateOutcome::Fail),
                    reason: None,
                    passing: None,
                    accepted: None,
                    report: None,
                    coverage: None,
                }],
                differ: vec!["G4a (fixture)".into()],
                failed_checks: Vec::new(),
            }),
        });
        let md = pull_request(&card);
        assert!(md.contains("open this pull request as a **draft**"), "{md}");
        assert!(
            md.contains("| `apps/orders/src/a.ts` | both changed the same lines |"),
            "{md}"
        );
        assert!(md.contains("`t1` → `t2`"), "{md}");
        assert!(md.contains("were **not re-gated**: `other`."), "{md}");
        assert!(
            md.contains("Changed by hand (the app as it lands differs from the tool's output): `apps/orders/src/a.ts`, `apps/orders/src/b.ts`."),
            "{md}"
        );
        assert!(
            md.contains("| G4a (fixture) | not run | fail | **changed by hand** |"),
            "{md}"
        );
        // A chart changed by hand is a deviation to accept, not a problem of the run.
        assert!(
            !card_failures(&card)
                .iter()
                .any(|f| f.contains("as it lands"))
        );
        // A landed G6 is the fleet's own check of a tree a person edited: it fails the run.
        let mut broken = card.clone();
        if let Some(landed) = broken.fleet.as_mut().and_then(|f| f.landed.as_mut()) {
            landed.gates[0].gate = GateId::G6;
            landed.gates[0].mode = None;
        }
        assert!(
            card_failures(&broken)
                .iter()
                .any(|f| f == "G6 fails on the app as it lands, with its hand edits"),
            "{:?}",
            card_failures(&broken)
        );
        assert!(
            md.contains("covered every app: the component library changed"),
            "{md}"
        );
    }

    #[test]
    fn a_page_that_threw_on_load_is_the_first_failure_named() {
        let mut card = scorecard(identity(), &Results::default(), Vec::new(), BTreeMap::new());
        card.steps.push(StepScore {
            step: "g6".into(),
            status: StepStatus::Failed,
            seconds: 1.0,
            detail: None,
            pages: Vec::new(),
            carried: None,
        });
        card.failed_checks = vec![FailedCheck {
            gate: GateId::G4b,
            mode: Some(DataMode::Live),
            subject: "Board".into(),
            check: PAGE_THREW.into(),
            message: "Error: a refused default".into(),
            accepted: None,
        }];
        let failures = card_failures(&card);
        assert_eq!(
            failures[0],
            "dashboard Board: the page threw on load in live mode: Error: a refused default"
        );
        assert!(
            failures[1..]
                .iter()
                .any(|f| f.starts_with("step g6 failed"))
        );
    }

    /// A layout check is one zone and one kind of issue, or one dashboard's console errors: the
    /// unit the portfolio's G4b count is in, which is not the number of zone issues.
    #[test]
    fn a_layout_check_is_one_zone_and_kind_or_one_dashboards_console() {
        let g4a: G4aReport = serde_json::from_value(
            serde_json::json!({"app": "a", "outcome": "pass", "worksheets": []}),
        )
        .unwrap();
        let g4b: G4bReport = serde_json::from_value(serde_json::json!({
            "app": "a",
            "outcome": "fail",
            "dashboards": [{
                "dashboard": "D",
                "outcome": "fail",
                "counts": {"compared": 1, "drawn": 1, "hidden": 0, "passing": 0, "unchecked": 0,
                           "undrawnObjects": 0, "unreported": 0},
                "console": ["first", "second"],
                "zones": [{
                    "zone": "z",
                    "zoneId": 1,
                    "kind": "sheet",
                    "issues": [
                        {"kind": "renderWarning", "message": "a"},
                        {"kind": "renderWarning", "message": "b"},
                        {"kind": "placeholder", "message": "c"}
                    ]
                }]
            }]
        }))
        .unwrap();
        let results = Results {
            fixture: Some((g4a, g4b)),
            ..Results::default()
        };
        let checks: Vec<(String, String)> = failed_checks(&results)
            .into_iter()
            .map(|c| (c.subject, c.check))
            .collect();
        let pair = |s: &str, c: &str| (s.to_owned(), c.to_owned());
        assert_eq!(
            checks,
            [
                pair("D", "console"),
                pair("D/z", "renderWarning"),
                pair("D/z", "placeholder")
            ],
            "three issues and two console lines are three checks"
        );
    }
}
