//! The data path, through its public interface only: [`rfm_pipeline::migrate_data`] and what it
//! returns ([`rfm_pipeline::Migrated`], or [`rfm_pipeline::MigrateError`] with what it
//! established before it stopped). Nothing here knows the layout of the data path's output
//! directory: the artifacts it lists are taken by name. Everything the rest of the run needs from
//! the data path is copied into [`DataOutcome`] or [`DataFailure`] here, so that a change to the
//! data path's interface is absorbed in this file.

use std::collections::BTreeMap;
use std::path::PathBuf;

use rfm_assemble::data::DataQueries;
use rfm_fabric::marker::JobMarkers;
use rfm_fabric::{FabricClient, HttpClient, OneLakeClient, PowerBiClient};
use rfm_ir::gates::{Evidence, G1Report, GateOutcome, WorkspaceItems};
use rfm_pipeline::artifact;
use rfm_pipeline::fusion::FusedScore;
use rfm_pipeline::run::{DEFAULT_SCENARIO, SheetFailure};

use crate::RunOptions;

/// What the data path produced, in the run's terms.
#[derive(Debug, Clone)]
pub struct DataOutcome {
    /// The semantic model's name.
    pub model: String,
    /// The semantic model's item id. Never written to a file.
    pub model_id: Option<String>,
    /// The data path's steps that can be skipped: name, whether it ran (false: skipped as
    /// current), seconds. Loading the workbook and planning, which are local and always run,
    /// are left out, so that no step ran means the data path did no work in Fabric.
    pub steps: Vec<(String, bool, f64)>,
    /// Per visible worksheet of the default scenario, in the data path's order.
    pub sheets: Vec<DataSheet>,
    /// G0, evaluated on the staged copy whether staging ran or was skipped as current.
    pub g0: Option<GateOutcome>,
    /// The planned queries of the default scenario, for the app.
    pub queries: DataQueries,
    /// The default scenario's data plan: each worksheet's query module, for the modules gate and
    /// G3.
    pub plan: rfm_ir::plan::DataPlan,
    /// Geographic reports and answers from this run's default state, by worksheet name.
    pub geographic: BTreeMap<String, rfm_pipeline::run::GeographicAnswer>,
    /// The capture the data path gated against.
    pub capture: PathBuf,
    /// The data path's result key for the default scenario: equal keys mean the plan, the
    /// queries and the model's contents are unchanged, so equal query results.
    pub key: String,
    /// The data path's artifacts, by name (`data.<name>`), relative to the run's output.
    pub artifacts: BTreeMap<String, String>,
    /// A stated deviation of the data: per model column, the dates the model cannot hold that
    /// were written as null (table, column, count).
    pub unheld_dates: Vec<(String, String, u64)>,
    /// The workspace items the data path created, deleted and left.
    pub items: WorkspaceItems,
    /// The prints of the plan a census of this tool would make of the workbook
    /// ([`crate::judged::offline_prints`]); empty when it could not be made.
    pub prints: crate::judged::PlanPrints,
}

/// Why the data path stopped, and what it established before.
#[derive(Debug, Clone)]
pub struct DataFailure {
    /// The data path's message.
    pub message: String,
    /// G0, when staging was evaluated.
    pub g0: Option<GateOutcome>,
    /// The artifacts written before it stopped, as in [`DataOutcome::artifacts`].
    pub artifacts: BTreeMap<String, String>,
    /// What blocks each worksheet, by name, as in [`DataSheet::blockers`], when the plan was
    /// written before it stopped (a plan that leaves no worksheet planned stops the data path, and
    /// its blockers are the reason). A worksheet the plan gave a query is held by one line of
    /// [`DATA_STOPPED`], whose message is the data path's.
    pub blockers: BTreeMap<String, Vec<String>>,
    /// The worksheets the plan written before it stopped gave a query.
    pub planned: std::collections::BTreeSet<String>,
    /// The workspace items the data path created, deleted and left before it stopped.
    pub items: Box<WorkspaceItems>,
}

/// One worksheet as the data path saw it.
#[derive(Debug, Clone)]
pub struct DataSheet {
    /// The worksheet name.
    pub name: String,
    /// Whether a query was planned.
    pub planned: bool,
    /// What blocks it, one line each; for a planned worksheet, what its run found in the result
    /// that holds it back ([`crate::portfolio::held_by_run`]).
    pub blockers: Vec<String>,
    /// What its query answers over the capacity's budget, one line each.
    pub warnings: Vec<String>,
    /// The result's row count.
    pub rows: Option<usize>,
    /// The median warm query time, of the runs that were not throttled.
    pub median_warm_ms: Option<u64>,
    /// G1.
    pub g1: Option<GateOutcome>,
    /// Why the query failed, when it did.
    pub error: Option<String>,
    /// Why G1 did not pass, in one word, when it did not ([`g1_cause`]).
    pub cause: Option<String>,
    /// What G1 or the query said, in one line, when G1 did not pass ([`g1_detail`]).
    pub detail: Option<String>,
    /// How the fused query that serves the worksheet failed, using the same classes as its own.
    pub fused_failure: Option<String>,
    /// The fused query's name and its failure message.
    pub fused_detail: Option<String>,
    /// The strength of G1's pass, from its report ([`rfm_ir::gates::G1Report::evidence`]).
    pub evidence: Option<Evidence>,
    /// Its filter controls' domains, compared with Tableau's, in the plan's order; empty when
    /// it has no control.
    pub domains: Vec<DomainCheck>,
    /// The earlier reading of Tableau's clock at which G1 passed, when it failed at the
    /// capture's time while its plan differs over the clock window
    /// ([`rfm_pipeline::run::SheetScore::clock_matched_earlier`]).
    pub clock_matched_earlier: Option<String>,
}

/// One filter control's domain, as the data path's domain gate judged it
/// ([`rfm_pipeline::domains`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DomainCheck {
    /// The filtered field's id in the capture.
    pub field: String,
    /// The comparison's outcome; `None` when it was not compared.
    pub outcome: Option<GateOutcome>,
    /// Which rule decided it: `a` (what its page shows), `b` (a relevant slider the evidence
    /// does not show), `c` (the domain Tableau's API returns); `None` when none did, or the
    /// control could not be paired with one control of its page.
    pub rule: Option<char>,
    /// Why it was not compared or not evaluable, one of a closed set of camelCase words
    /// ([`DOMAIN_CAUSES`]): the gate's reason when it is not evaluable
    /// (`relevantSliderUnmeasured`, `controlPairingAmbiguous`, `filtersNotCaptured` when the
    /// capture holds no filters of its worksheet, else [`DOMAIN_NOT_EVALUABLE`]);
    /// [`DOMAINS_NOT_CAPTURED`] when the capture holds no domains; [`BLOCKED`] when the plan gave
    /// it no query; [`DOMAIN_ERROR`] when the query or the comparison could not run. `None` when
    /// it was compared (passed or failed).
    pub cause: Option<String>,
    /// The error's message, when it could not run.
    pub error: Option<String>,
    /// The members (or bounds) its query listed.
    pub listed: Option<usize>,
    /// The members (or bounds) Tableau listed.
    pub captured: Option<usize>,
    /// Whether it lists members (a list or a slider), which a page can show; not the bounds of
    /// a range, which only the API's domain judges.
    pub members: bool,
}

/// The cause of a control not compared because the capture was taken without its domains.
pub const DOMAINS_NOT_CAPTURED: &str = "domainsNotCaptured";

/// The cause of a control whose worksheet's filters the capture does not hold: Tableau's API reads
/// the filters of the worksheets on the sheet a scenario shows, so a capture whose scenarios show
/// that sheet compares it.
pub const FILTERS_NOT_CAPTURED: &str = "filtersNotCaptured";

/// The cause of a control whose domain query or comparison could not run.
pub const DOMAIN_ERROR: &str = "error";

/// The cause of a control the gate found not evaluable without naming a reason.
pub const DOMAIN_NOT_EVALUABLE: &str = "notEvaluable";

/// Every cause [`DomainCheck::cause`] takes: a closed set, so a reader can group by it.
pub const DOMAIN_CAUSES: [&str; 7] = [
    "relevantSliderUnmeasured",
    "controlPairingAmbiguous",
    FILTERS_NOT_CAPTURED,
    DOMAINS_NOT_CAPTURED,
    BLOCKED,
    DOMAIN_ERROR,
    DOMAIN_NOT_EVALUABLE,
];

/// A control's [`DomainCheck::cause`], from what its score records: the gate's reason when it is
/// not evaluable, whether its domains were not captured, its outcome, and whether its query is
/// blocked (it has blockers, or no form).
pub(crate) fn domain_cause(
    not_evaluable: Option<&str>,
    uncaptured: bool,
    outcome: Option<GateOutcome>,
    blocked: bool,
) -> Option<String> {
    if let Some(reason) = not_evaluable {
        Some(reason.to_owned())
    } else if uncaptured {
        Some(DOMAINS_NOT_CAPTURED.to_owned())
    } else if matches!(outcome, Some(GateOutcome::Pass | GateOutcome::Fail)) {
        None
    } else if outcome.is_some() {
        Some(DOMAIN_NOT_EVALUABLE.to_owned())
    } else if blocked {
        Some(BLOCKED.to_owned())
    } else {
        Some(DOMAIN_ERROR.to_owned())
    }
}

impl DomainCheck {
    fn of(score: &rfm_pipeline::domains::DomainScore) -> Self {
        use rfm_pipeline::domains::Basis;
        let rule = score.basis.and_then(|basis| match basis {
            Basis::Shown => Some('a'),
            Basis::RelevantSlider => Some('b'),
            Basis::Domain => Some('c'),
            Basis::Ambiguous => None,
        });
        let cause = domain_cause(
            score.not_evaluable.map(|r| r.as_str()),
            score.uncaptured,
            score.outcome,
            !score.blockers.is_empty() || score.form.is_none(),
        );
        Self {
            field: score.field.clone(),
            outcome: score.outcome,
            rule,
            cause,
            error: score.error.clone().filter(|_| !score.uncaptured),
            listed: score.listed,
            captured: score.captured,
            members: score.listing == rfm_ir::plan::ControlListing::Members,
        }
    }
}

/// Why G1 did not pass on a worksheet, in one word, as the check names it: `queryError` when
/// Fabric answered the query with an error instead of rows; the failure's class when the query
/// did not answer (`queryTimedOut`, `queryMemoryLimit`, or `refused` by one of its runtime
/// guards); the reason G1 could not judge (`worksheetNotFound`, …); or the failure classes G1
/// found, joined with `+` (`rowCount+missingGroups`). None when it passed or had no query.
#[must_use]
pub fn g1_cause(
    g1: Option<GateOutcome>,
    failure: Option<&str>,
    classes: &[String],
    not_evaluable: Option<&str>,
    error: Option<&str>,
) -> Option<String> {
    if let Some(failure) = failure {
        return Some(failure.to_owned());
    }
    match g1 {
        Some(GateOutcome::Pass) => None,
        Some(GateOutcome::NotEvaluable) => Some(not_evaluable.unwrap_or("notEvaluable").to_owned()),
        Some(GateOutcome::Fail) if !classes.is_empty() => Some(classes.join("+")),
        Some(GateOutcome::Fail) => Some("fail".to_owned()),
        None => error.map(|_| "queryError".to_owned()),
    }
}

/// What G1 or the query said about a worksheet that did not pass, in one line, beside its
/// [`g1_cause`]: the guard's message, the time limit, or the `queryMemoryLimit` message when
/// the query did not answer; G1's message when it could not judge; the row counts, the first
/// issue and the first near miss (a key differing only in spelling, [`near_miss_line`]),
/// when it failed; Fabric's error when the query was refused. None when G1 passed.
#[must_use]
pub fn g1_detail(
    g1: Option<GateOutcome>,
    failure: Option<&rfm_pipeline::run::SheetFailure>,
    report: Option<&serde_json::Value>,
    error: Option<&str>,
) -> Option<String> {
    if let Some(failure) = failure {
        return Some(match failure {
            SheetFailure::Refused { message, .. } | SheetFailure::OpeningValue { message, .. } => {
                message.clone()
            }
            SheetFailure::QueryTimedOut {
                run,
                limit_seconds,
                seconds,
                ..
            } => format!(
                "run {run} did not answer within {limit_seconds:.0} s ({seconds:.1} s spent on \
                 the worksheet's queries)"
            ),
            SheetFailure::QueryMemoryLimit { .. } => failure.message(),
            other => other.class().to_owned(),
        });
    }
    match g1 {
        Some(GateOutcome::Pass) => None,
        Some(GateOutcome::NotEvaluable) => report
            .and_then(|r| r["notEvaluable"]["message"].as_str())
            .map(str::to_owned),
        Some(GateOutcome::Fail) => report.map(|r| {
            let rows = &r["rows"];
            let n = |name: &str| {
                rows[name]
                    .as_u64()
                    .map_or("-".to_owned(), |n| n.to_string())
            };
            let mut line = format!(
                "rows oracle={} candidate={} matched={} oracleOnly={} candidateOnly={}",
                n("oracle"),
                n("candidate"),
                n("matched"),
                n("oracleOnly"),
                n("candidateOnly")
            );
            if let Some(issue) = r["issues"][0]["message"].as_str() {
                line.push_str("; ");
                line.push_str(issue);
            }
            if let Some(near) = near_miss_line(&r["diagnosis"]["nearMisses"]) {
                line.push_str("; ");
                line.push_str(&near);
            }
            line
        }),
        None => error.map(str::to_owned),
    }
}

/// G1's first near miss, as a reader of a truth row needs it: how many keys differ only in
/// spelling (letter case or surrounding spaces) or only as blank against missing, the column and
/// the first pair. None when G1 found none.
fn near_miss_line(near: &serde_json::Value) -> Option<String> {
    let first = &near["examples"][0]["differences"][0];
    let column = first["column"].as_str()?;
    let what = match first["hint"].as_str() {
        Some("nullHandling") => "a blank against a missing value",
        _ => "spelling (letter case or surrounding spaces)",
    };
    let cell = |v: &serde_json::Value| {
        v.as_str()
            .map_or_else(|| v.to_string(), |s| format!("{s:?}"))
    };
    Some(format!(
        "{} keys differ only in {what}; first in {}: Tableau {}, app {}",
        near["pairs"].as_u64().unwrap_or(1),
        field_of(column),
        cell(&first["oracle"]),
        cell(&first["candidate"]),
    ))
}

/// The field a column instance stands for: `Customer Name` from
/// `[federated.x].[none:Customer Name:nk]`; the identifier itself when it is not of that form.
fn field_of(instance: &str) -> &str {
    let last = instance
        .rsplit_once("].[")
        .map_or(instance, |(_, last)| last)
        .trim_start_matches('[')
        .trim_end_matches(']');
    let mut parts = last.splitn(2, ':');
    match (
        parts.next(),
        parts.next().and_then(|rest| rest.rsplit_once(':')),
    ) {
        (Some(_), Some((name, _))) if !name.is_empty() => name,
        _ => last,
    }
}

/// G1's report on each worksheet, by name, from its reports in `dir`.
fn g1_reports(dir: &std::path::Path) -> BTreeMap<String, serde_json::Value> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return BTreeMap::new();
    };
    entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let text = std::fs::read_to_string(entry.path()).ok()?;
            let report: serde_json::Value = serde_json::from_str(&text).ok()?;
            Some((report["worksheet"].as_str()?.to_owned(), report))
        })
        .collect()
}

/// The directory, under the run's output, the data path writes to.
pub const DATA_DIR: &str = "data";

/// The directory, under the run's output, the plan a census of this tool would make is written
/// to ([`crate::judged::offline_prints`]).
pub const OFFLINE_DIR: &str = "offline";

/// The directory, under the run's output, a fixture-only run writes its offline plan to
/// ([`offline`]).
pub const FIXTURE_DATA_DIR: &str = "fixture-data";

/// The data path's steps that always run locally.
const LOCAL_STEPS: [&str; 2] = ["load", "plan"];

/// The data of a fixture-only run: the default scenario planned on this machine, with nothing
/// staged, derived, deployed or queried. Without [`RunOptions::statistics`], the column names are
/// the workbook's own ([`rfm_plan::NameMap::synthetic`], not the staged copy's), no statistics
/// inform the plan, so the rules that read them are off, and no finishing columns are added. With
/// it, the plan is the data path's own plan step's on the staged copy an earlier run on Fabric
/// left ([`rfm_pipeline::StagedCopy`], [`rfm_pipeline::plan_on_staged_copy`]): its names, types
/// and statistics, the finishing columns and the blocked worksheets' hand-offs, under the run's
/// model id; a copy this build would not plan on is refused with the reason. Either way maps are
/// not geocoded. The clock is read from the capture in the first time zone, as the data path
/// reads it. Writes the plan and its conformance states under [`FIXTURE_DATA_DIR`]; every
/// worksheet's G1 is left unjudged. Returns what the plan was made on.
///
/// # Errors
///
/// Without a capture, when the staged copy is refused, or when the workbook cannot be loaded or
/// planned.
pub fn offline(
    options: &RunOptions,
) -> Result<(DataOutcome, rfm_ir::gates::FixturePlan), DataFailure> {
    let failed = |message: String| DataFailure {
        message,
        g0: None,
        artifacts: BTreeMap::new(),
        blockers: BTreeMap::new(),
        planned: std::collections::BTreeSet::new(),
        items: Box::default(),
    };
    let capture_path = options
        .capture
        .clone()
        .ok_or_else(|| failed("a fixture-only run needs a capture (--capture)".to_owned()))?;
    let capture: rfm_ir::oracle::OracleCapture = crate::util::read_json(&capture_path)
        .map_err(|e| failed(format!("cannot read the capture: {e}")))?;
    let loaded = rfm_pipeline::load(&options.workbook).map_err(|e| failed(e.to_string()))?;
    if let Some(dir) = options.statistics.as_deref() {
        let (copy, basis) = fixture_copy(&options.workbook, dir).map_err(failed)?;
        let (plan, plan_json, artifacts) = plan_on_copy(options, &copy).map_err(failed)?;
        return Ok((
            fixture_outcome(options, &loaded, plan, &plan_json, capture_path, artifacts),
            basis,
        ));
    }
    let names = rfm_plan::NameMap::synthetic(&loaded.workbook);
    let basis = rfm_ir::gates::FixturePlan::Synthetic;
    let clock = match options.time_zones.first() {
        Some(&zone) => Some(
            rfm_plan::Clock::at(&capture.provenance.captured_at, zone).ok_or_else(|| {
                failed(format!(
                    "the capture's time `{}` is not an RFC 3339 instant",
                    capture.provenance.captured_at
                ))
            })?,
        ),
        None => None,
    };
    let plan_options = rfm_plan::PlanOptions {
        deviation: None,
        clock,
        grouping: rfm_plan::GroupingLimits::MEASURED,
        finishing: rfm_plan::FinishingColumns::None,
    };
    // The same switch the assembler is given (`Run::assemble`), so that a map the app would draw
    // is also planned.
    let experiments = rfm_plan::Experiments {
        maps: options.experimental_maps,
        ..rfm_plan::Experiments::default()
    };
    let workbook_model = &loaded.resolution.model;
    let saved = rfm_plan::plan_with(workbook_model, &names, &plan_options, &experiments).plan;
    let model = match capture.scenario(DEFAULT_SCENARIO) {
        Some(captured) => rfm_pipeline::scenario::apply_capture(
            workbook_model,
            &saved.inputs,
            captured,
            &rfm_pipeline::scenario::CaptureContext::new(Some(&capture), &saved.actions),
            None,
        ),
        None => rfm_pipeline::scenario::apply_inputs(
            workbook_model,
            &saved.inputs,
            DEFAULT_SCENARIO,
            &[],
            None,
            None,
        ),
    }
    .map_err(|e| failed(format!("the saved state cannot be applied: {e}")))?
    .model;
    let (plan, conformance) = rfm_plan::sharing_names(|| {
        let rules = (&plan_options, &experiments);
        let plan = rfm_plan::plan_with(&model, &names, &plan_options, &experiments).plan;
        let cases = rfm_plan::template::conformance(&model, &names, rules, &plan, &[]);
        let ((fused, fused_excess), (requests, request_excess)) =
            rfm_plan::requests::fused_and_request_conformance(
                &model,
                &names,
                rules,
                &rfm_plan::requests::app_requests(&plan),
                &[],
            );
        let text = rfm_plan::conformance::artifact(
            cases,
            (fused, &fused_excess),
            (requests, &request_excess),
        )
        .and_then(|file| rfm_plan::conformance::text(&file));
        (plan, text)
    });
    let conformance =
        conformance.map_err(|e| failed(format!("cannot write the conformance states: {e}")))?;
    let dir = options.out.join(FIXTURE_DATA_DIR);
    let plan_json = serde_json::to_vec_pretty(&plan)
        .map_err(|e| failed(format!("cannot write the plan: {e}")))?;
    crate::util::write(&dir.join("plan.json"), &plan_json).map_err(|e| failed(e.to_string()))?;
    crate::util::write(&dir.join("conformance.json"), conformance)
        .map_err(|e| failed(e.to_string()))?;
    let artifacts = [
        (format!("data.{}", artifact::PLAN), "plan.json"),
        (
            format!("data.{}", artifact::CONFORMANCE),
            "conformance.json",
        ),
    ]
    .into_iter()
    .map(|(name, file)| (name, format!("{FIXTURE_DATA_DIR}/{file}")))
    .collect();
    Ok((
        fixture_outcome(options, &loaded, plan, &plan_json, capture_path, artifacts),
        basis,
    ))
}

/// What a fixture-only run's data is, from its default scenario's `plan` (written as
/// `plan_json`): every worksheet's G1 unjudged, nothing deployed.
fn fixture_outcome(
    options: &RunOptions,
    loaded: &rfm_pipeline::Loaded,
    plan: rfm_ir::plan::DataPlan,
    plan_json: &[u8],
    capture: PathBuf,
    artifacts: BTreeMap<String, String>,
) -> DataOutcome {
    let line = |b: &rfm_pipeline::BlockerLine| format!("{} {}: {}", b.code, b.construct, b.message);
    let sheets = rfm_pipeline::plan_report(&loaded.file_name, &plan)
        .worksheets
        .into_iter()
        .map(|status| DataSheet {
            name: status.name.clone(),
            planned: status.planned,
            blockers: status.blockers.iter().map(line).collect(),
            warnings: status.warnings.iter().map(line).collect(),
            rows: None,
            median_warm_ms: None,
            g1: None,
            error: None,
            cause: None,
            detail: None,
            evidence: None,
            domains: Vec::new(),
            clock_matched_earlier: None,
            fused_failure: None,
            fused_detail: None,
        })
        .collect();
    let prints = crate::judged::offline_prints(&options.workbook, &options.out.join(OFFLINE_DIR))
        .ok()
        .flatten()
        .unwrap_or_default();
    DataOutcome {
        geographic: BTreeMap::new(),
        model: String::new(),
        model_id: None,
        steps: Vec::new(),
        sheets,
        g0: None,
        queries: DataQueries::from_plan(&plan),
        key: crate::util::sha256(plan_json),
        plan,
        capture,
        artifacts,
        unheld_dates: Vec::new(),
        items: WorkspaceItems::default(),
        prints,
    }
}

/// The names a fixture-only run plans `workbook` (read from `path`) on, and that basis: the
/// synthetic ones without `statistics`, else the staged copy's, with the rules that read
/// statistics on, as the data path names them.
///
/// # Errors
///
/// Why the staged copy at `statistics` is refused.
#[cfg(test)]
fn fixture_names(
    path: &std::path::Path,
    workbook: &rfm_ir::workbook::Workbook,
    statistics: Option<&std::path::Path>,
) -> Result<(rfm_plan::NameMap, rfm_ir::gates::FixturePlan), String> {
    let Some(dir) = statistics else {
        return Ok((
            rfm_plan::NameMap::synthetic(workbook),
            rfm_ir::gates::FixturePlan::Synthetic,
        ));
    };
    let (copy, basis) = fixture_copy(path, dir)?;
    let tables = copy.tables_for(path).map_err(|e| e.to_string())?;
    Ok((
        rfm_plan::NameMap::from_staged(workbook, &tables)
            .on_staged_copy(rfm_pipeline::run::DEFAULT_STATISTICS_COMMAND),
        basis,
    ))
}

/// The staged copy at `dir` a fixture-only run plans the workbook at `path` on, and that basis.
///
/// # Errors
///
/// Why the copy is refused: there is none, or this build would not plan on it.
fn fixture_copy(
    path: &std::path::Path,
    dir: &std::path::Path,
) -> Result<(rfm_pipeline::StagedCopy, rfm_ir::gates::FixturePlan), String> {
    let refused = |reason: String| {
        format!(
            "--statistics: the staged copy at {} is refused: {reason}",
            dir.display()
        )
    };
    let (_, copy) = rfm_pipeline::StagedCopy::read(dir).map_err(refused)?;
    copy.tables_for(path).map_err(refused)?;
    let basis = rfm_ir::gates::FixturePlan::StagedCopy {
        staging_run: copy.staging.run_id.clone().unwrap_or_default(),
        statistics_program: rfm_pipeline::staged_copy::statistics_program()
            .chars()
            .take(12)
            .collect(),
    };
    Ok((copy, basis))
}

/// The default scenario's plan, its bytes as written, and the artifacts by name.
type PlannedCopy = (rfm_ir::plan::DataPlan, Vec<u8>, BTreeMap<String, String>);

/// Plans on `copy` with the data path's own plan step ([`rfm_pipeline::plan_on_staged_copy`]),
/// with the options [`migrate`] gives it, into [`FIXTURE_DATA_DIR`]: the plan is the one the
/// data path makes on that copy, finishing columns and hand-off documents included. Returns the
/// default scenario's plan, its bytes as written, and the artifacts by name.
///
/// # Errors
///
/// Why it could not be planned.
fn plan_on_copy(
    options: &RunOptions,
    copy: &rfm_pipeline::StagedCopy,
) -> Result<PlannedCopy, String> {
    let migrate = migrate_options(options, options.out.join(FIXTURE_DATA_DIR))?;
    let planned = rfm_pipeline::plan_on_staged_copy(&migrate, copy, &mut |_| {})
        .map_err(|e| e.to_string())?;
    let (_, dir, plan) = planned
        .scenarios
        .into_iter()
        .find(|(id, _, _)| id == DEFAULT_SCENARIO)
        .ok_or_else(|| "the plan has no default scenario".to_owned())?;
    let plan_json = crate::util::read(&dir.join("plan.json")).map_err(|e| e.to_string())?;
    let relative = |file: &str| {
        dir.join(file)
            .strip_prefix(&options.out)
            .map_or_else(|_| dir.join(file), std::path::Path::to_path_buf)
            .to_string_lossy()
            .replace('\\', "/")
    };
    let artifacts = [
        (artifact::PLAN, "plan.json"),
        (artifact::CONFORMANCE, "conformance.json"),
        (artifact::DIAGNOSTICS, "diagnostics.json"),
    ]
    .into_iter()
    .map(|(name, file)| (format!("data.{name}"), relative(file)))
    .collect();
    Ok((plan, plan_json, artifacts))
}

/// The data path's options for this run, written to `out`: everything [`migrate`] and a
/// fixture-only plan on a staged copy ([`plan_on_copy`]) share, so that both plan alike.
///
/// # Errors
///
/// An option the data path refuses.
fn migrate_options(
    options: &RunOptions,
    out: PathBuf,
) -> Result<rfm_pipeline::MigrateOptions, String> {
    let mut migrate = rfm_pipeline::MigrateOptions::new(
        options.workbook.clone(),
        options.view_url.clone(),
        options.staging_id.clone(),
        out,
        options.workspace_id.clone(),
        options.lakehouse.clone(),
    )
    .map_err(|e| e.to_string())?;
    if let Some(id) = &options.model_id {
        migrate.set_model_id(id).map_err(|e| e.to_string())?;
    }
    migrate.allow_staging = options.allow_staging;
    migrate.time_zones.clone_from(&options.time_zones);
    migrate.spark_lane.clone_from(&options.spark_lane);
    migrate.keep_failed_notebooks = options.keep_failed_notebooks;
    migrate.spark_session = options.spark_session;
    migrate.finishing = options.finishing;
    migrate.experiments.maps = options.experimental_maps;
    if let Some(model) = &options.model {
        model.clone_into(&mut migrate.model_name);
    }
    migrate.capture.clone_from(&options.capture);
    migrate.capture_view.clone_from(&options.capture_view);
    Ok(migrate)
}

/// Runs the data path on the default scenario; G1's layer-null rule is decided by the hovers of
/// Tableau's rendered view, and the filter controls by its pages, only when given `view`: the
/// view the run concluded it reads (none while the batch is still taking it); every step runs
/// again when `force`.
pub fn migrate(
    options: &RunOptions,
    view: Option<&std::path::Path>,
    force: bool,
    progress: &mut dyn FnMut(&str),
) -> Result<DataOutcome, DataFailure> {
    let out = options.out.join(DATA_DIR);
    let failed = |message: String| DataFailure {
        message,
        g0: None,
        artifacts: BTreeMap::new(),
        blockers: BTreeMap::new(),
        planned: std::collections::BTreeSet::new(),
        items: Box::default(),
    };
    let plan_path = options
        .out
        .join(DATA_DIR)
        .join("scenarios")
        .join(DEFAULT_SCENARIO)
        .join("plan.json");
    let mut migrate = migrate_options(options, out).map_err(failed)?;
    // Tableau's rendered view decides G1's layer-null rule by its hovers; totals are not gated
    // on it here.
    migrate.hovers = view.map(std::path::Path::to_path_buf);
    // Every filter control's domain is compared with Tableau's: with what its worksheet's page
    // shows in the rendered view when the hovers are read, else with the capture's domains.
    migrate.domains = true;
    migrate.force = force;
    if !(options.deploy || options.g5_without_deploy) {
        // G1 needs one answer per query; warm timings only inform G5, which a run that does
        // not deploy does not judge.
        migrate.warm_runs = 0;
    }

    let http = HttpClient::new(options.tokens.clone());
    let fabric = FabricClient::new(http.clone());
    let fabric = match &options.spark_lane {
        Some(lock) => fabric.with_job_markers(JobMarkers::beside(lock)),
        None => fabric,
    };
    let clients = rfm_pipeline::Clients {
        fabric,
        onelake: OneLakeClient::new(http.clone(), &options.workspace_id),
        powerbi: PowerBiClient::new(http),
    };
    // A second's margin: a file's time can lag the precise clock by a tick of the coarse one.
    let started = std::time::SystemTime::now() - std::time::Duration::from_secs(1);
    let migrated = rfm_pipeline::migrate_data(&clients, &migrate, &mut |line| progress(line))
        .map_err(|e| {
            let message = e.to_string();
            let (blockers, planned) = written_plan(&plan_path, &message, started);
            DataFailure {
                message,
                g0: e.g0,
                artifacts: named(&e.artifacts, &BTreeMap::new()),
                blockers,
                planned,
                items: e.items.clone(),
            }
        })?;
    let (score, data) = migrated
        .scenario(DEFAULT_SCENARIO)
        .ok_or_else(|| failed("the data path did not run the default scenario".to_owned()))?;

    let scorecard = &migrated.scorecard;
    let reports = g1_reports(&plan_path.with_file_name("g1"));
    let steps = scorecard
        .steps
        .iter()
        .filter(|(name, _)| !LOCAL_STEPS.contains(&name.as_str()))
        .map(|(name, record)| (name.clone(), record.status == "ran", record.seconds))
        .collect();
    let sheets = score
        .worksheets
        .iter()
        .map(|sheet| {
            let (fused_failure, fused_detail) = fused_outcome(&score.fused, &sheet.name);
            DataSheet {
                name: sheet.name.clone(),
                planned: sheet.planned,
                blockers: sheet
                    .blockers
                    .iter()
                    .chain(&sheet.held)
                    .map(|b| format!("{} {}: {}", b.code, b.construct, b.message))
                    .collect(),
                warnings: sheet
                    .warnings
                    .iter()
                    .map(|b| format!("{} {}: {}", b.code, b.construct, b.message))
                    .collect(),
                rows: sheet.rows,
                median_warm_ms: sheet
                    .query
                    .as_ref()
                    .filter(|q| !q.warm_ms.is_empty())
                    .and_then(rfm_pipeline::run::QueryTimings::unthrottled_median_warm_ms),
                g1: sheet.g1,
                error: sheet.error.clone(),
                cause: g1_cause(
                    sheet.g1,
                    sheet.failure.as_ref().map(SheetFailure::class),
                    &sheet
                        .classes
                        .iter()
                        .map(|c| c.as_str().to_owned())
                        .collect::<Vec<_>>(),
                    reports
                        .get(&sheet.name)
                        .and_then(|r| r["notEvaluable"]["reason"].as_str()),
                    sheet.error.as_deref(),
                ),
                detail: g1_detail(
                    sheet.g1,
                    sheet.failure.as_ref(),
                    reports.get(&sheet.name),
                    sheet.error.as_deref(),
                ),
                fused_failure,
                fused_detail,
                evidence: reports
                    .get(&sheet.name)
                    .and_then(|r| serde_json::from_value::<G1Report>(r.clone()).ok())
                    .and_then(|r| r.evidence()),
                domains: sheet.domains.iter().map(DomainCheck::of).collect(),
                clock_matched_earlier: sheet.clock_matched_earlier.clone(),
            }
        })
        .collect();
    let prints =
        match crate::judged::offline_prints(&options.workbook, &options.out.join(OFFLINE_DIR)) {
            Ok(prints) => prints.unwrap_or_default(),
            Err(e) => {
                progress(&format!(
                    "what each worksheet was judged on is unknown: {e}"
                ));
                crate::judged::PlanPrints::default()
            }
        };
    Ok(DataOutcome {
        geographic: score
            .worksheets
            .iter()
            .filter_map(|sheet| Some((sheet.name.clone(), sheet.geographic.clone()?)))
            .collect(),
        model: scorecard.model.clone(),
        model_id: Some(migrated.model_item_id.clone()),
        steps,
        sheets,
        g0: Some(scorecard.g0),
        queries: {
            let mut queries = DataQueries::from_plan(&data.plan);
            queries.set_geonames(
                scorecard
                    .geocoded
                    .iter()
                    .map(|c| ((c.table.clone(), c.column.clone()), c.counts.geonames)),
            );
            queries
        },
        plan: data.plan.clone(),
        capture: migrated.capture.clone(),
        key: data.key.clone(),
        artifacts: named(&migrated.artifacts, &data.artifacts),
        unheld_dates: scorecard
            .unheld_dates
            .iter()
            .map(|u| (u.table.clone(), u.column.clone(), u.count))
            .collect(),
        items: scorecard.items.clone(),
        prints,
    })
}

/// Whether G1 held the worksheet for want of a hover on a layer the summary data leaves Null
/// (`layerNullUnconfirmed`).
#[must_use]
pub fn layer_null_unconfirmed(sheet: &DataSheet) -> bool {
    sheet.cause.as_deref() == Some(rfm_ir::gates::NotEvaluableReason::LayerNullUnconfirmed.as_str())
}

/// The data path's outcome once G1's layer-null rule has been decided again by the hovers of the
/// rendered view that arrived after the data path ran (`again`: the data path run a second time,
/// with them), with a line saying how many held worksheets it decided and, when a filter control
/// was judged, how many are now compared with what their page shows; or, when `again` is not of
/// the same results (another key: the plan, the queries or the model changed between the two
/// runs, so its sheets are not those the app was built from), why `first` stands. Only a
/// worksheet `first` held for want of hovers takes G1 from `again`; every other worksheet keeps
/// G1 exactly as first judged and takes only its filter controls from `again`.
///
/// # Errors
///
/// The reason `first` stands.
pub fn rejudged(first: &DataOutcome, again: DataOutcome) -> Result<(DataOutcome, String), String> {
    if again.key != first.key {
        return Err(
            "the data path's results changed between its two runs (another key): G1 stands as \
             first judged"
                .to_owned(),
        );
    }
    let held: Vec<&str> = first
        .sheets
        .iter()
        .filter(|s| layer_null_unconfirmed(s))
        .map(|s| s.name.as_str())
        .collect();
    let still = again
        .sheets
        .iter()
        .filter(|s| layer_null_unconfirmed(s) && held.contains(&s.name.as_str()))
        .count();
    let controls_before = first
        .sheets
        .iter()
        .flat_map(|s| &s.domains)
        .filter(|d| d.rule == Some('a'))
        .count();
    let mut again = again;
    for sheet in &mut again.sheets {
        if held.contains(&sheet.name.as_str()) {
            continue;
        }
        if let Some(before) = first.sheets.iter().find(|s| s.name == sheet.name) {
            let domains = std::mem::take(&mut sheet.domains);
            *sheet = DataSheet {
                domains,
                ..before.clone()
            };
        }
    }
    let detail = format!(
        "G1's layer-null rule decided again by the hovers of Tableau's rendered view, which \
         arrived after the data path: {} of {} worksheet(s) held for want of them decided",
        held.len() - still,
        held.len()
    );
    let controls = |outcome: &DataOutcome| {
        outcome
            .sheets
            .iter()
            .flat_map(|s| &s.domains)
            .filter(|d| d.rule == Some('a'))
            .count()
    };
    let detail = if first.sheets.iter().any(controls_judged) {
        format!(
            "{detail}; the filter controls judged again with its pages: {} compared with what \
             their page shows (rule a), {controls_before} before",
            controls(&again),
        )
    } else {
        detail
    };
    Ok((again, detail))
}

/// Whether the worksheet has a filter control that the rendered view's pages could judge (rule
/// a) and that was judged without them: one that lists members and whose query ran, not judged
/// by its page. A range, a control with no query and one whose query failed gain nothing from
/// the pages, so they never set off a second run.
#[must_use]
pub fn controls_judged(sheet: &DataSheet) -> bool {
    sheet.domains.iter().any(judged_without_page)
}

/// Whether the rendered view's pages could judge the control (rule a) when it was judged
/// without them: it lists members, its query ran and listed them, and its page did not judge it.
fn judged_without_page(check: &DomainCheck) -> bool {
    check.members
        && check.rule != Some('a')
        && check.listed.is_some()
        && !matches!(check.cause.as_deref(), Some(BLOCKED | DOMAIN_ERROR))
}

/// The data path's outcome once its filter controls judged without the pages of Tableau's
/// rendered view ([`controls_judged`]) have been judged again with them, now that the view has
/// arrived: from the answers the data path saved for their queries, so no query is sent and no
/// step of the data path runs again ([`rfm_pipeline::run::rejudge_on_pages`]). Every worksheet
/// keeps G1 and every other control exactly as first judged; a control its page does not show
/// stands as first judged. With a line saying how many controls are now compared with what their
/// page shows.
///
/// # Errors
///
/// Why `first` stands: the data path left no domain answers, or the workbook, the capture or the
/// view could not be read.
pub fn rejudge_controls(
    options: &RunOptions,
    first: &DataOutcome,
    view: &std::path::Path,
) -> Result<(DataOutcome, String), String> {
    let stands = |why: String| format!("{why}; the filter controls stand as first judged");
    let domains = first
        .artifacts
        .get("data.domains")
        .map(|path| options.out.join(path))
        .ok_or_else(|| stands("the data path saved no domain answers".to_owned()))?;
    let eligible = |name: &str, index: usize| {
        first
            .sheets
            .iter()
            .find(|s| s.name == name)
            .and_then(|s| s.domains.get(index))
            .is_some_and(judged_without_page)
    };
    let judged = rfm_pipeline::run::rejudge_on_pages(
        &rfm_pipeline::run::PagesRejudge {
            workbook: &options.workbook,
            capture: &first.capture,
            view,
            domains: &domains,
            plan: &first.plan,
            scenario: DEFAULT_SCENARIO,
        },
        &eligible,
    )
    .map_err(|e| stands(e.to_string()))?;
    let by_page = |outcome: &DataOutcome| {
        outcome
            .sheets
            .iter()
            .flat_map(|s| &s.domains)
            .filter(|d| d.rule == Some('a'))
            .count()
    };
    let mut again = first.clone();
    replace_controls(
        &mut again,
        judged
            .iter()
            .map(|(name, index, score)| (name.as_str(), *index, DomainCheck::of(score))),
    );
    let detail = format!(
        "the filter controls judged again with the pages of Tableau's rendered view, which \
         arrived after the data path, from the answers it saved (no query sent, no step run \
         again; G1 as first judged): {} compared with what their page shows (rule a), {} before",
        by_page(&again),
        by_page(first),
    );
    Ok((again, detail))
}

/// Puts each control judged again (its worksheet, its index among the worksheet's controls)
/// in place of its first judgement. The two are paired by position and checked by field: one
/// whose field differs is not the same control, and the control stands as first judged.
fn replace_controls<'a>(
    outcome: &mut DataOutcome,
    judged: impl IntoIterator<Item = (&'a str, usize, DomainCheck)>,
) {
    for (name, index, judged) in judged {
        if let Some(check) = outcome
            .sheets
            .iter_mut()
            .find(|s| s.name == name)
            .and_then(|s| s.domains.get_mut(index))
            .filter(|check| check.field == judged.field)
        {
            *check = judged;
        }
    }
}

/// The cause of a control with no domain query: the plan blocks it.
pub const BLOCKED: &str = "blocked";

/// The construct that holds a worksheet the plan gave a query when the data path stopped before
/// its query ran: the tool called it ready and the run could not judge it, so it is blocked at
/// run ([`crate::portfolio::held_by_run`]), not dropped from the ready count.
pub const DATA_STOPPED: &str = "dataStopped";

/// What a plan written before the data path stopped says: what blocks each worksheet, one line
/// each as [`DataSheet::blockers`] has them, a worksheet it gave a query held by one line of
/// [`DATA_STOPPED`] carrying `message`; and the worksheets it gave a query. Nothing when there
/// is no plan, it cannot be read, or it was written before `since` (by an earlier run, when this
/// one stopped before planning).
fn written_plan(
    path: &std::path::Path,
    message: &str,
    since: std::time::SystemTime,
) -> (
    BTreeMap<String, Vec<String>>,
    std::collections::BTreeSet<String>,
) {
    let mut blockers = BTreeMap::new();
    let mut planned = std::collections::BTreeSet::new();
    let written = std::fs::metadata(path).and_then(|m| m.modified());
    if !written.is_ok_and(|written| written >= since) {
        return (blockers, planned);
    }
    let Ok(text) = std::fs::read_to_string(path) else {
        return (blockers, planned);
    };
    let Ok(plan) = serde_json::from_str::<serde_json::Value>(&text) else {
        return (blockers, planned);
    };
    let field = |v: &serde_json::Value, name: &str| v[name].as_str().unwrap_or_default().to_owned();
    for sheet in plan["worksheets"].as_array().into_iter().flatten() {
        let name = field(sheet, "name");
        let mut lines: Vec<String> = sheet["blockers"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|b| {
                format!(
                    "{} {}: {}",
                    field(b, "code"),
                    field(b, "construct"),
                    field(b, "message")
                )
            })
            .collect();
        if !sheet["query"].is_null() {
            lines.push(format!(
                "run {DATA_STOPPED}: the data path stopped before its query ran: {message}"
            ));
            planned.insert(name.clone());
        }
        if !lines.is_empty() {
            blockers.insert(name, lines);
        }
    }
    (blockers, planned)
}

fn fused_outcome(fused: &[FusedScore], worksheet: &str) -> (Option<String>, Option<String>) {
    fused
        .iter()
        .filter(|f| f.error.is_some())
        .find_map(|f| {
            let member = f.members.iter().find(|m| m.name == worksheet)?;
            let class = f.failure.as_ref().map_or("queryError", SheetFailure::class);
            Some((Some(class.to_owned()), member.error.clone()))
        })
        .unwrap_or_default()
}

/// The data path's artifacts under the run's names (`data.<name>`), relative to the run's
/// output. The deployment report keeps its earlier name, `data.model`.
fn named(
    run: &BTreeMap<String, String>,
    scenario: &BTreeMap<String, String>,
) -> BTreeMap<String, String> {
    run.iter()
        .chain(scenario)
        .map(|(name, path)| {
            let name = if name == artifact::DEPLOY {
                "model"
            } else {
                name
            };
            (format!("data.{name}"), format!("{DATA_DIR}/{path}"))
        })
        .collect()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) const MEMORY_ERROR: &str = "the DAX query failed (HTTP 400): Resource Governance: \
                                          This query uses more memory than the configured limit. \
                                          Details: consumed memory 1024 MB, memory limit 1024 MB.";

    pub(crate) fn memory_refusal() -> SheetFailure {
        SheetFailure::QueryMemoryLimit {
            limit_mb: Some(1024),
            bytes: 30,
            aggregate_calls: 1,
            message: MEMORY_ERROR.into(),
        }
    }

    pub(crate) fn sheet_with_fused(name: &str, g1: GateOutcome, fused: &[FusedScore]) -> DataSheet {
        let (fused_failure, fused_detail) = fused_outcome(fused, name);
        DataSheet {
            name: name.into(),
            planned: true,
            blockers: vec![],
            warnings: vec![],
            rows: Some(3),
            median_warm_ms: None,
            g1: Some(g1),
            error: None,
            cause: None,
            detail: None,
            fused_failure,
            fused_detail,
            evidence: None,
            domains: vec![],
            clock_matched_earlier: None,
        }
    }

    #[test]
    fn fused_failure_projects_only_to_its_members() {
        let error = "the DAX query failed (HTTP 400): a syntax error";
        let fused = [FusedScore::failed(
            "fused-1",
            &[
                ("A".into(), Some(GateOutcome::Pass)),
                ("B".into(), Some(GateOutcome::Fail)),
            ],
            error.into(),
            None,
        )];
        let detail = format!("`fused-1`: {error}");
        for (name, g1) in [("A", GateOutcome::Pass), ("B", GateOutcome::Fail)] {
            let sheet = sheet_with_fused(name, g1, &fused);
            assert_eq!(sheet.g1, Some(g1));
            assert_eq!(sheet.fused_failure.as_deref(), Some("queryError"));
            assert_eq!(sheet.fused_detail.as_deref(), Some(detail.as_str()));
        }
        let other = sheet_with_fused("C", GateOutcome::Pass, &fused);
        assert_eq!((other.fused_failure, other.fused_detail), (None, None));
    }

    #[test]
    fn memory_limit_g1_cause_and_detail_name_the_service_refusal() {
        let failure = memory_refusal();
        assert_eq!(
            g1_cause(
                Some(GateOutcome::Fail),
                Some(failure.class()),
                &[],
                None,
                None
            )
            .as_deref(),
            Some("queryMemoryLimit")
        );
        assert_eq!(
            g1_detail(Some(GateOutcome::Fail), Some(&failure), None, None),
            Some(failure.message())
        );
    }

    #[test]
    fn a_layer_null_rule_judged_again_replaces_the_first_only_on_the_same_results() {
        let sheet = |name: &str, cause: Option<&str>| DataSheet {
            cause: cause.map(str::to_owned),
            ..sheet_with_fused(
                name,
                if cause.is_some() {
                    GateOutcome::NotEvaluable
                } else {
                    GateOutcome::Pass
                },
                &[],
            )
        };
        let outcome = |key: &str, sheets: Vec<DataSheet>| DataOutcome {
            geographic: BTreeMap::new(),
            model: "m".into(),
            model_id: None,
            steps: vec![],
            sheets,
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
            key: key.into(),
            artifacts: BTreeMap::new(),
            unheld_dates: vec![],
            items: Default::default(),
            prints: Default::default(),
        };
        let held = "layerNullUnconfirmed";
        let first = outcome(
            "k",
            vec![
                sheet("A", Some(held)),
                sheet("B", Some(held)),
                sheet("C", None),
            ],
        );
        assert_eq!(
            first
                .sheets
                .iter()
                .filter(|s| layer_null_unconfirmed(s))
                .count(),
            2
        );
        // A decided by a hover (here a pass), B still held: one of two decided.
        let again = outcome(
            "k",
            vec![sheet("A", None), sheet("B", Some(held)), sheet("C", None)],
        );
        let (outcome_again, detail) = rejudged(&first, again).unwrap();
        assert!(!layer_null_unconfirmed(&outcome_again.sheets[0]));
        assert!(
            detail.ends_with("1 of 2 worksheet(s) held for want of them decided"),
            "{detail}"
        );
        // Results that changed between the two runs are not those the app was built from.
        let other = outcome(
            "k2",
            vec![sheet("A", None), sheet("B", None), sheet("C", None)],
        );
        let why = rejudged(&first, other).unwrap_err();
        assert!(why.contains("G1 stands as first judged"), "{why}");
    }

    #[test]
    fn a_rejudge_set_off_by_filter_controls_alone_leaves_g1_as_first_judged() {
        let control = |rule: char, members: bool, cause: Option<&str>| DomainCheck {
            field: "[Region]".into(),
            outcome: cause.is_none().then_some(GateOutcome::Pass),
            rule: cause.is_none().then_some(rule),
            cause: cause.map(str::to_owned),
            error: None,
            listed: Some(4),
            captured: Some(4),
            members,
        };
        let sheet = |g1: GateOutcome, domains: Vec<DomainCheck>| DataSheet {
            name: "A".into(),
            planned: true,
            blockers: vec![],
            warnings: vec![],
            rows: Some(3),
            median_warm_ms: None,
            g1: Some(g1),
            error: None,
            cause: None,
            detail: None,
            fused_failure: None,
            fused_detail: None,
            evidence: None,
            domains,
            clock_matched_earlier: None,
        };
        let outcome = |sheets: Vec<DataSheet>| DataOutcome {
            geographic: BTreeMap::new(),
            model: "m".into(),
            model_id: None,
            steps: vec![],
            sheets,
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
        };
        // Only a list judged without its page sets off a second run: not a range, a control with
        // no query, one whose query failed, or one its page already judged.
        let with = |d: DomainCheck| sheet(GateOutcome::Pass, vec![d]);
        assert!(controls_judged(&with(control('c', true, None))));
        assert!(controls_judged(&with(control(
            'c',
            true,
            Some(DOMAINS_NOT_CAPTURED)
        ))));
        assert!(!controls_judged(&with(control('c', false, None))));
        assert!(!controls_judged(&with(control('c', true, Some(BLOCKED)))));
        assert!(!controls_judged(&with(control(
            'c',
            true,
            Some(DOMAIN_ERROR)
        ))));
        assert!(!controls_judged(&with(control('a', true, None))));
        // The view was pending at the data step and present at the rejudge: no worksheet was
        // held for its hovers, so the second run's G1 (here, as if it differed) is not taken.
        let first = outcome(vec![sheet(
            GateOutcome::Pass,
            vec![control('c', true, None)],
        )]);
        let again = outcome(vec![sheet(
            GateOutcome::Fail,
            vec![control('a', true, None)],
        )]);
        let (decided, detail) = rejudged(&first, again).unwrap();
        assert_eq!(decided.sheets[0].g1, Some(GateOutcome::Pass));
        assert_eq!(decided.sheets[0].domains[0].rule, Some('a'));
        // A page judgement is paired with its control by position and field: one whose field
        // is not the control's at that position (here a blocked control first) changes nothing.
        let blocked = DomainCheck {
            field: "[Year]".into(),
            ..control('c', true, Some(BLOCKED))
        };
        let mut two = outcome(vec![sheet(
            GateOutcome::Pass,
            vec![blocked.clone(), control('c', true, None)],
        )]);
        replace_controls(
            &mut two,
            [
                ("A", 0, control('a', true, None)),
                ("A", 1, control('a', true, None)),
            ],
        );
        assert_eq!(two.sheets[0].domains[0].field, "[Year]");
        assert_eq!(two.sheets[0].domains[0].cause.as_deref(), Some(BLOCKED));
        assert_eq!(two.sheets[0].domains[1].rule, Some('a'));
        assert!(
            detail.contains("0 of 0 worksheet(s) held")
                && detail.ends_with("1 compared with what their page shows (rule a), 0 before"),
            "{detail}"
        );
    }

    #[test]
    fn g1s_cause_is_the_word_its_check_names() {
        use GateOutcome::{Fail, NotEvaluable, Pass};
        let classes = ["rowCount".to_owned(), "missingGroups".to_owned()];
        assert_eq!(g1_cause(Some(Pass), None, &[], None, None), None);
        assert_eq!(g1_cause(None, None, &[], None, None), None);
        assert_eq!(
            g1_cause(None, None, &[], None, Some("400")).as_deref(),
            Some("queryError")
        );
        assert_eq!(
            g1_cause(Some(Fail), Some("refused"), &classes, None, None).as_deref(),
            Some("refused")
        );
        assert_eq!(
            g1_cause(Some(Fail), None, &classes, None, None).as_deref(),
            Some("rowCount+missingGroups")
        );
        assert_eq!(
            g1_cause(
                Some(NotEvaluable),
                None,
                &[],
                Some("worksheetNotFound"),
                None
            )
            .as_deref(),
            Some("worksheetNotFound")
        );
    }

    #[test]
    fn g1s_detail_is_what_g1_or_the_query_said_in_one_line() {
        use GateOutcome::{Fail, NotEvaluable, Pass};
        let failed = serde_json::json!({
            "rows": {"oracle": 4, "candidate": 3, "matched": 3, "oracleOnly": 1},
            "issues": [{"kind": "unmappedColumn", "message": "column X has no partner"}]
        });
        let unjudged = serde_json::json!({
            "notEvaluable": {"reason": "clockZoneUndecided", "message": "two zones disagree"}
        });
        assert_eq!(g1_detail(Some(Pass), None, Some(&failed), None), None);
        assert_eq!(
            g1_detail(Some(Fail), None, Some(&failed), None).as_deref(),
            Some(
                "rows oracle=4 candidate=3 matched=3 oracleOnly=1 candidateOnly=-; column X has \
                 no partner"
            )
        );
        assert_eq!(
            g1_detail(Some(NotEvaluable), None, Some(&unjudged), None).as_deref(),
            Some("two zones disagree")
        );
        assert_eq!(
            g1_detail(None, None, None, Some("Fabric: bad DAX")).as_deref(),
            Some("Fabric: bad DAX")
        );
        let timed_out = rfm_pipeline::run::SheetFailure::QueryTimedOut {
            run: 0,
            limit_seconds: 120.0,
            worksheet_limit_seconds: 300.0,
            seconds: 120.4,
        };
        assert_eq!(
            g1_detail(Some(Fail), Some(&timed_out), None, None).as_deref(),
            Some("run 0 did not answer within 120 s (120.4 s spent on the worksheet's queries)")
        );
    }

    #[test]
    fn a_spelling_difference_names_its_column_and_first_pair_in_the_detail() {
        let report = serde_json::json!({
            "rows": {"oracle": 1344, "candidate": 1344, "matched": 1328,
                     "oracleOnly": 16, "candidateOnly": 16},
            "classes": ["textNormalization"],
            "diagnosis": {"nearMisses": {"pairs": 16, "examples": [{
                "differences": [{
                    "column": "[federated.0c4q].[none:Customer Name:nk]",
                    "hint": "textNormalization",
                    "oracle": "Acme Ltd",
                    "candidate": "Acme LTD"
                }]
            }]}}
        });
        assert_eq!(
            g1_detail(Some(GateOutcome::Fail), None, Some(&report), None).as_deref(),
            Some(
                "rows oracle=1344 candidate=1344 matched=1328 oracleOnly=16 candidateOnly=16; \
                 16 keys differ only in spelling (letter case or surrounding spaces); first in \
                 Customer Name: Tableau \"Acme Ltd\", app \"Acme LTD\""
            )
        );
        assert_eq!(field_of("[Calculation_1]"), "Calculation_1");
        assert_eq!(field_of("[ds].[sum:Sales:qk]"), "Sales");
    }

    #[test]
    fn a_plan_written_before_the_data_path_stopped_gives_its_blockers_and_holds_its_queries() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("plan.json");
        let since = std::time::SystemTime::now() - std::time::Duration::from_secs(1);
        let (blockers, planned) = written_plan(&path, "boom", since);
        assert!(
            blockers.is_empty() && planned.is_empty(),
            "no plan, nothing"
        );
        std::fs::write(
            &path,
            r#"{"worksheets":[
                {"name":"S","query":null,"blockers":[{"code":"PLN0006","construct":"caseVariants","message":"m"}]},
                {"name":"T","query":null,"blockers":[]},
                {"name":"Q","query":{"name":"q"},"blockers":[]}]}"#,
        )
        .unwrap();
        let (blockers, planned) = written_plan(&path, "cannot build the model: two tables", since);
        assert_eq!(
            blockers,
            BTreeMap::from([
                ("S".to_owned(), vec!["PLN0006 caseVariants: m".to_owned()]),
                (
                    "Q".to_owned(),
                    vec![
                        "run dataStopped: the data path stopped before its query ran: cannot \
                         build the model: two tables"
                            .to_owned()
                    ]
                ),
            ])
        );
        assert_eq!(planned, std::collections::BTreeSet::from(["Q".to_owned()]));
        assert_eq!(
            crate::portfolio::construct_of(&blockers["Q"][0]),
            Some(("data", DATA_STOPPED))
        );
        // An earlier run's plan, left when this one stopped before planning, says nothing.
        let later = std::time::SystemTime::now() + std::time::Duration::from_secs(60);
        let (blockers, planned) = written_plan(&path, "is of another view", later);
        assert!(blockers.is_empty() && planned.is_empty());
    }

    #[test]
    fn the_data_paths_artifacts_are_named_under_the_runs_output() {
        let run = BTreeMap::from([
            (artifact::G0.to_owned(), "g0.json".to_owned()),
            (artifact::DEPLOY.to_owned(), "deploy.json".to_owned()),
        ]);
        let scenario = BTreeMap::from([(
            artifact::PLAN.to_owned(),
            "scenarios/default/plan.json".to_owned(),
        )]);
        assert_eq!(
            named(&run, &scenario),
            BTreeMap::from([
                ("data.g0".to_owned(), "data/g0.json".to_owned()),
                ("data.model".to_owned(), "data/deploy.json".to_owned()),
                (
                    "data.plan".to_owned(),
                    "data/scenarios/default/plan.json".to_owned()
                ),
            ])
        );
    }

    /// The golden workbook packaged with a stand-in extract, and the staged copy of it a run on
    /// Fabric would have left, its `Region` holding `region_variants` values that differ only in
    /// case.
    fn staged_golden(
        dir: &std::path::Path,
        input_key: Option<&str>,
        region_variants: u64,
    ) -> (rfm_testkit::Fixture, std::path::PathBuf) {
        let golden = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../assemble/tests/golden/golden-orders.twb");
        let workbook = rfm_testkit::TwbxBuilder::new()
            .file("golden-orders.twb", std::fs::read(golden).unwrap())
            .file("Data/Extracts/orders.hyper", b"stand-in".to_vec())
            .write_temp("golden-orders.twbx");
        let key = match input_key {
            Some(key) => key.to_owned(),
            None => rfm_pipeline::staging_key(workbook.path()).unwrap(),
        };
        let columns = [
            ("Region", "TEXT", "region", "string"),
            ("Segment", "TEXT", "segment", "string"),
            ("Sales", "DOUBLE", "sales", "double"),
            ("Profit", "DOUBLE", "profit", "double"),
            ("Order Date", "DATE", "order_date", "date"),
        ];
        let staged: Vec<serde_json::Value> = columns
            .iter()
            .map(|(name, hyper, delta, ty)| {
                serde_json::json!({"name": name, "hyperType": hyper, "nullable": true,
                                   "deltaName": delta, "deltaType": ty, "mapping": "exact"})
            })
            .collect();
        let counted: Vec<serde_json::Value> = columns
            .iter()
            .map(|(_, _, delta, _)| {
                let folded = if *delta == "region" {
                    4 - region_variants
                } else {
                    4
                };
                serde_json::json!({"name": delta, "distinctCount": 4,
                                   "caseFoldedDistinctCount": folded, "nonAsciiCount": 0,
                                   "trailingSpaceCount": 0, "offGridCount": 0})
            })
            .collect();
        let copy = serde_json::json!({
            "schemaVersion": rfm_pipeline::staged_copy::STAGED_COPY_VERSION,
            "staging": {
                "schemaVersion": 1, "stagingId": "g", "runId": "r1", "inputKey": key,
                "status": "succeeded",
                "tables": [{
                    "extract": "Data/Extracts/orders.hyper", "schema": "Extract",
                    "table": "Extract", "status": "succeeded", "deltaTable": "g_orders",
                    "columns": staged,
                    "deltaStats": {"rowCount": 4, "rowChecksum": "0", "columns": []}
                }]
            },
            "statistics": {
                "schemaVersion": 1, "stagingId": "g", "stagingRunId": "r1",
                "stagingInputKey": key,
                "runs": [{"runId": "x", "status": "succeeded",
                          "program": rfm_pipeline::staged_copy::statistics_program()}],
                "tables": [{"deltaTable": "g_orders", "rowCount": 4, "columns": counted}]
            }
        });
        let run = dir.join("earlier");
        std::fs::create_dir_all(run.join("data")).unwrap();
        std::fs::write(
            run.join("data").join(rfm_pipeline::STAGED_COPY_FILE),
            serde_json::to_vec(&copy).unwrap(),
        )
        .unwrap();
        (workbook, run)
    }

    /// Whether each worksheet of the golden workbook is planned on `names`, and its blockers' messages.
    fn planned(
        workbook: &std::path::Path,
        names: &rfm_plan::NameMap,
    ) -> BTreeMap<String, (bool, Vec<String>)> {
        let loaded = rfm_pipeline::load(workbook).unwrap();
        let plan = rfm_plan::plan(
            &loaded.resolution.model,
            names,
            &rfm_plan::PlanOptions::default(),
        )
        .plan;
        rfm_pipeline::plan_report(&loaded.file_name, &plan)
            .worksheets
            .into_iter()
            .map(|s| {
                let messages = s.blockers.iter().map(|b| b.message.clone()).collect();
                (s.name, (s.planned, messages))
            })
            .collect()
    }

    #[test]
    fn a_fixture_plan_on_a_staged_copy_reads_its_names_and_statistics() {
        let dir = tempfile::tempdir().unwrap();
        let (workbook, run) = staged_golden(dir.path(), None, 1);
        let loaded = rfm_pipeline::load(workbook.path()).unwrap();

        let (synthetic, basis) = fixture_names(workbook.path(), &loaded.workbook, None).unwrap();
        assert_eq!(basis, rfm_ir::gates::FixturePlan::Synthetic);
        let (copied, basis) = fixture_names(workbook.path(), &loaded.workbook, Some(&run)).unwrap();
        let rfm_ir::gates::FixturePlan::StagedCopy {
            staging_run,
            statistics_program,
        } = basis
        else {
            panic!("planned on {basis:?}");
        };
        assert_eq!(staging_run, "r1");
        assert_eq!(statistics_program.len(), 12);

        // The case-variants rule reads the copy's counts: the worksheet grouped by the region is
        // planned on synthetic names and blocked on the copy, as on Fabric.
        let offline = planned(workbook.path(), &synthetic);
        let fabric = planned(workbook.path(), &copied);
        assert!(offline["Sales by Region"].0, "{offline:?}");
        assert!(!fabric["Sales by Region"].0);
        assert!(
            fabric["Sales by Region"]
                .1
                .iter()
                .any(|m| m.contains("differ only in case")),
            "{fabric:?}"
        );

        // Without variants, the copy plans it, so nothing else blocks it.
        let other = tempfile::tempdir().unwrap();
        let (workbook, run) = staged_golden(other.path(), None, 0);
        let loaded = rfm_pipeline::load(workbook.path()).unwrap();
        let (copied, _) = fixture_names(workbook.path(), &loaded.workbook, Some(&run)).unwrap();
        assert!(planned(workbook.path(), &copied)["Sales by Region"].0);
    }

    #[test]
    fn a_staged_copy_this_build_would_not_plan_on_is_refused_with_the_reason() {
        let dir = tempfile::tempdir().unwrap();
        let (workbook, run) = staged_golden(dir.path(), Some("another-key"), 1);
        let loaded = rfm_pipeline::load(workbook.path()).unwrap();
        let refused = fixture_names(workbook.path(), &loaded.workbook, Some(&run)).unwrap_err();
        assert!(
            refused.starts_with("--statistics: the staged copy at ")
                && refused.contains(
                    "is refused: it is a copy of other extracts or of another \
                                     staging program"
                ),
            "{refused}"
        );
        let missing = fixture_names(
            workbook.path(),
            &loaded.workbook,
            Some(&dir.path().join("none")),
        )
        .unwrap_err();
        assert!(
            missing.contains("there is no staged-copy.json"),
            "{missing}"
        );
    }

    #[test]
    fn a_fixture_plan_on_a_staged_copy_is_the_data_paths_plan_with_its_hand_offs() {
        let dir = tempfile::tempdir().unwrap();
        let (workbook, run) = staged_golden(dir.path(), None, 1);
        let golden = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../assemble/tests/golden/capture.json");
        let mut options = rfm_pipeline::MigrateOptions::new(
            workbook.path().to_path_buf(),
            "https://example.invalid/views/GoldenOrders/Overview".to_owned(),
            "g".to_owned(),
            dir.path().join("out"),
            "workspace".to_owned(),
            "rfm_dev_lakehouse".to_owned(),
        )
        .unwrap();
        options.capture = Some(golden);
        let (copy, _) = fixture_copy(workbook.path(), &run).unwrap();
        let on_copy = rfm_pipeline::plan_on_staged_copy(&options, &copy, &mut |_| {}).unwrap();
        let (scenario, scenario_dir, plan) = &on_copy.scenarios[0];
        assert_eq!(scenario, DEFAULT_SCENARIO);

        // The same worksheets planned and blocked as on the copy's names, and the blocked one
        // gets its hand-off, which only the data path's finishing step adds.
        let loaded = rfm_pipeline::load(workbook.path()).unwrap();
        let (copied, _) = fixture_names(workbook.path(), &loaded.workbook, Some(&run)).unwrap();
        let expected = planned(workbook.path(), &copied);
        let report = rfm_pipeline::plan_report(&loaded.file_name, plan);
        for sheet in &report.worksheets {
            assert_eq!(sheet.planned, expected[&sheet.name].0, "{}", sheet.name);
        }
        let blocked = plan
            .worksheets
            .iter()
            .find(|w| w.name == "Sales by Region")
            .unwrap();
        assert!(rfm_plan::remainder::render(blocked).is_some());
        assert!(
            scenario_dir
                .join("remainder")
                .join(format!("{}.md", rfm_plan::names::slug(&blocked.name)))
                .is_file()
        );
        assert!(scenario_dir.join("conformance.json").is_file());
        assert!(dir.path().join("out").join("design.json").is_file());
    }
}
