//! The portfolio summary: one row per workbook of a batch and the totals over all of them, as
//! JSON and as a self-contained page in the style of the run's. Built from each workbook's
//! scorecard alone, so it can be rebuilt at any time from a batch's output directory.
//!
//! It is designed for thousands of rows: the totals and the work plan (the constructs that block
//! the most worksheets) come first, the rows are sorted failed first, and the page is one static
//! table.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::Path;

use rfm_ir::gates::{
    DataMode, DomainCounts, Evidence, GateId, GateOutcome, RunResult, RunScorecard, SheetDomains,
    Strength, ToolIdentity, WorksheetScore,
};
use serde::{Deserialize, Serialize};

use crate::batch::{self, ACCEPTED_EXIT, Job, NOT_FULLY_EVALUATED_EXIT, Record};
use crate::page::{STYLE, base64_sha::style_hash, esc};
use crate::util;

/// The version of the portfolio format: 4 counts unpaired tooltip samples separately;
/// 3 added the tooltip line (the worksheet class passing
/// with tooltips not evaluated, the truth table's tooltips not judged, tooltips in wholly
/// migrated); 2 added the worksheet class passing with states unserved by name, omissions and
/// wholly migrated workbooks; earlier versions are still read.
pub const PORTFOLIO_VERSION: u32 = 4;

/// The summary of a batch.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Portfolio {
    /// [`PORTFOLIO_VERSION`].
    pub version: u32,
    /// The tool that ran the batch.
    pub tool: ToolIdentity,
    /// The manifest, as given.
    pub manifest: String,
    /// The truth table over every workbook that is not a control: the number the project is
    /// steered by.
    #[serde(default)]
    pub truth: Truth,
    /// The truth table over the controls, when the manifest marks any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub controls: Option<Truth>,
    /// Language-model tokens over every run (always zero).
    pub tokens: u64,
    /// Workbooks by result.
    pub results: Results,
    /// Worksheets over every workbook.
    pub worksheets: Worksheets,
    /// Wholly migrated workbooks, when any run says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub migrated: Option<Migrated>,
    /// Unserved states by cause over every worksheet, most states first: the interaction lanes'
    /// work plan.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unserved: Vec<UnservedCount>,
    /// Omissions by construct (one per sheet or dashboard condition), most first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub omissions: Vec<ConstructCount>,
    /// The constructs that keep worksheets from being planned or drawn, most worksheets first:
    /// the work plan.
    pub blockers: Vec<ConstructCount>,
    /// Placeholders by construct, most first.
    pub placeholders: Vec<ConstructCount>,
    /// Failed checks by gate and mode.
    pub failed_checks: Vec<GateChecks>,
    /// Each gate in each mode over the workbooks: whether it judged them, and why not.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub gates: Vec<GateWorkbooks>,
    /// Query modules complete and partial; none until the run reports them.
    pub modules: Option<Modules>,
    /// The workspace items the batch's runs created, deleted and left (a reused run counts
    /// what its run recorded).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub items: Option<ItemCounts>,
    /// The wall time of the runs this batch started, in seconds (reused runs count zero; each row
    /// keeps its own run's time).
    pub seconds: f64,
    /// The batch's wall time from start to portfolio, captures included, in seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wall_seconds: Option<f64>,
    /// The batch's capture step, when it ran.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub captures: Option<crate::captures::CaptureSummary>,
    /// One row per workbook, in the manifest's order.
    pub rows: Vec<Row>,
    /// What differs from an earlier batch (`fleet run --compare`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comparison: Option<crate::compare::Comparison>,
}

impl Portfolio {
    /// The workbooks that are not controls.
    #[must_use]
    pub fn portfolio_rows(&self) -> usize {
        self.rows.iter().filter(|r| !r.control).count()
    }
}

/// The truth table: of the worksheets the tool calls ready, how many G1 proves right, how many
/// it proves wrong, how many Fabric refused, how many could not be judged, and how many the run
/// blocked on what only staging can see; and why, by the cause the check names.
///
/// A worksheet is *ready* when the app's dashboards draw it with a component (not a placeholder)
/// and it is planned with a generated query, or is not planned only for constructs that the
/// run finds in the staged data and the workbook alone cannot show ([`found_by_run`]): the
/// tool's own claim, from the workbook, that it can migrate the worksheet.
/// `ready = pass + fail + refused + notJudged + tooltipsNotJudged + blockedAtRun`.
///
/// A ready worksheet passes only when G1 passes and its tooltips pass (compared and agreeing,
/// or switched off on both sides): G1 passing with tooltips that differ is `fail tooltips`, with
/// Tableau showing tooltips and the app none `fail tooltips:appShowsNone`, with tooltips not
/// evaluated `tooltipsNotJudged`, by the tooltips' reason.
///
/// Outside `ready`, a worksheet on the app's dashboards that is not planned for what the workbook
/// shows is *blocked at plan*, by its planning constructs: the data path's work plan within the
/// app.
///
/// The truth table judges the saved state: a partial module whose saved state passes G1 is a
/// pass here, and its unserved states are counted in the worksheet classes.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Truth {
    /// Ready.
    pub ready: usize,
    /// Ready, and G1 passes: right.
    pub pass: usize,
    /// Ready, and G1 fails: planned and wrong (a query that did not answer in time, or that one
    /// of its runtime guards refused, is here too, by its cause).
    pub fail: usize,
    /// Ready, and Fabric answered its query with an error.
    pub refused: usize,
    /// Ready, and G1 could not judge it or did not run.
    pub not_judged: usize,
    /// Ready, G1 passes, and its tooltips were not evaluated (or a scorecard before version 5
    /// did not record them).
    #[serde(default)]
    pub tooltips_not_judged: usize,
    /// Ready from the workbook, and not planned for what staging found, or planned and held back
    /// for what its result holds ([`held_by_run`]).
    pub blocked_at_run: usize,
    /// Not ready: on the app's dashboards and not planned, for what the workbook shows.
    #[serde(default)]
    pub blocked_at_plan: usize,
    /// The worksheets that are not ready (not drawn on the app's dashboards, drawn as a
    /// placeholder, or not planned) and that G1 judged anyway: passing.
    pub others_pass: usize,
    /// The same, failing.
    pub others_fail: usize,
    /// Of the ready worksheets that are not right, by cause (`fail rowCount+missingGroups`,
    /// `refused queryError`, `refused queryMemoryLimit`, `notJudged worksheetNotFound`,
    /// `blockedAtRun caseVariants`), and of
    /// the worksheets blocked at plan, by their planning constructs (`blockedAtPlan
    /// parameter+tableCalc`): worksheets.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub causes: BTreeMap<String, usize>,
    /// The right worksheets (G1 passes: `pass`, `fail` on a tooltip and `tooltipsNotJudged`)
    /// by the strength of their G1 evidence.
    #[serde(default, skip_serializing_if = "Strengths::is_empty")]
    pub strength: Strengths,
    /// The filter controls of every worksheet, ready or not, by the domain gate: counted in
    /// filter controls, not worksheets, and apart from G1 (a failing control fails its workbook
    /// and leaves every count above unchanged). Empty when no scorecard records them (version 5
    /// and earlier, or no worksheet with a control).
    #[serde(default, skip_serializing_if = "FilterControls::is_empty")]
    pub domains: FilterControls,
}

/// Filter controls by the domain gate, summed over worksheets: those compared with Tableau's,
/// by the rule that decided (`a`, what the page shows; `b`, a relevant slider the view does not
/// show; `c`, the API's domain), those not compared, by cause ([`SheetDomains::not_judged`]),
/// and apart from them those not compared for want of something in the capture: its domains (an
/// older capture, not a regression: retaking it compares them) or the filters of their worksheet
/// (no scenario shows its sheet). `controls = pass + fail + notEvaluable + notCompared +
/// notCaptured + filtersNotCaptured`; the judged controls are `pass + fail`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FilterControls {
    /// Every filter control counted.
    pub controls: usize,
    /// The compared controls, by rule.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub rules: BTreeMap<String, DomainCounts>,
    /// The controls not compared, by cause, but for want of domains or filters in the capture.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub not_compared: BTreeMap<String, usize>,
    /// The controls not compared because their capture predates domains
    /// (`domainsNotCaptured`).
    #[serde(default)]
    pub not_captured: usize,
    /// The controls not compared because the capture holds no filters of their worksheet
    /// (`filtersNotCaptured`).
    #[serde(default)]
    pub filters_not_captured: usize,
    /// The worksheets with a failing control.
    #[serde(default)]
    pub failing_worksheets: usize,
}

impl FilterControls {
    /// Whether no control is counted.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.controls == 0
    }

    fn count(&mut self, sheet: &SheetDomains) {
        self.controls += sheet.controls();
        for (rule, counts) in &sheet.rules {
            let sum = self.rules.entry(rule.clone()).or_default();
            *sum = sum.plus(*counts);
        }
        for (cause, n) in &sheet.not_judged {
            if cause == crate::data::DOMAINS_NOT_CAPTURED {
                self.not_captured += n;
            } else if cause == crate::data::FILTERS_NOT_CAPTURED {
                self.filters_not_captured += n;
            } else {
                *self.not_compared.entry(cause.clone()).or_default() += n;
            }
        }
        self.failing_worksheets += usize::from(sheet.outcome == GateOutcome::Fail);
    }

    fn add(&mut self, other: &Self) {
        self.controls += other.controls;
        for (rule, counts) in &other.rules {
            let sum = self.rules.entry(rule.clone()).or_default();
            *sum = sum.plus(*counts);
        }
        for (cause, n) in &other.not_compared {
            *self.not_compared.entry(cause.clone()).or_default() += n;
        }
        self.not_captured += other.not_captured;
        self.filters_not_captured += other.filters_not_captured;
        self.failing_worksheets += other.failing_worksheets;
    }

    /// The controls compared with Tableau's and found passing or failing.
    #[must_use]
    pub fn judged(&self) -> usize {
        self.rules.values().map(|c| c.pass + c.fail).sum()
    }

    /// In a few words, for a workbook's line: `filter controls 30 judged / 26 not captured`,
    /// the second counting both the controls whose capture predates domains and those whose
    /// worksheet's filters it lacks.
    #[must_use]
    pub fn judged_line(&self) -> String {
        format!(
            "filter controls {} judged / {} not captured",
            self.judged(),
            self.not_captured + self.filters_not_captured
        )
    }

    /// In one line: `filter controls 31: 22 judged / 4 not captured; 20 pass, 2 fail (on 1
    /// worksheet(s)), 3 not evaluable, 2 not compared, 2 in captures that predate domains, 2
    /// whose worksheet's filters the capture lacks; by rule a 6 pass 2 fail, b 3 not evaluable,
    /// c 14 pass; not compared by cause: blocked 2`.
    #[must_use]
    pub fn line(&self) -> String {
        let total = self
            .rules
            .values()
            .fold(DomainCounts::default(), |sum, c| sum.plus(*c));
        let not_compared: usize = self.not_compared.values().sum();
        let mut line = format!(
            "filter controls {}: {} judged / {} not captured; {} pass, {} fail (on {} \
             worksheet(s)), {} not evaluable, {} not compared",
            self.controls,
            self.judged(),
            self.not_captured + self.filters_not_captured,
            total.pass,
            total.fail,
            self.failing_worksheets,
            total.not_evaluable,
            not_compared
        );
        if self.not_captured > 0 {
            line.push_str(&format!(
                ", {} in captures that predate domains",
                self.not_captured
            ));
        }
        if self.filters_not_captured > 0 {
            line.push_str(&format!(
                ", {} whose worksheet's filters the capture lacks",
                self.filters_not_captured
            ));
        }
        if !self.rules.is_empty() {
            let rules: Vec<String> = self
                .rules
                .iter()
                .map(|(rule, c)| {
                    let mut parts = vec![rule.clone()];
                    for (n, what) in [
                        (c.pass, "pass"),
                        (c.fail, "fail"),
                        (c.not_evaluable, "not evaluable"),
                    ] {
                        if n > 0 {
                            parts.push(format!("{n} {what}"));
                        }
                    }
                    parts.join(" ")
                })
                .collect();
            line.push_str(&format!("; by rule {}", rules.join(", ")));
        }
        if !self.not_compared.is_empty() {
            let causes: Vec<String> = self
                .not_compared
                .iter()
                .map(|(c, n)| format!("{c} {n}"))
                .collect();
            line.push_str(&format!("; not compared by cause: {}", causes.join(", ")));
        }
        line
    }
}

/// Right worksheets by the strength of their G1 pass ([`rfm_ir::gates::Strength`]): a pass of
/// any strength is a pass; the strength says how much it shows.
/// `right = varying + constant + single + keysOnly + notRecorded`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Strengths {
    /// Two or more rows, and at least one numeric measure takes more than one value.
    pub varying: usize,
    /// Two or more rows, and every numeric measure takes one value on Tableau's side.
    pub constant: usize,
    /// Of `constant`, those whose every constant is 0, 1, 100 or missing.
    #[serde(default)]
    pub constant_trivial: usize,
    /// One row.
    pub single: usize,
    /// No numeric measure compared.
    pub keys_only: usize,
    /// Not recorded: its G1 report predates the spread of measures (a data path skipped as
    /// current keeps its earlier report).
    #[serde(default)]
    pub not_recorded: usize,
}

impl Strengths {
    /// Whether no right worksheet is counted.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.varying + self.constant + self.single + self.keys_only + self.not_recorded == 0
    }

    fn count(&mut self, evidence: Option<Evidence>) {
        match evidence {
            None => self.not_recorded += 1,
            Some(e) => match e.strength {
                Strength::Varying => self.varying += 1,
                Strength::Constant => {
                    self.constant += 1;
                    if e.trivial {
                        self.constant_trivial += 1;
                    }
                }
                Strength::Single => self.single += 1,
                Strength::KeysOnly => self.keys_only += 1,
            },
        }
    }

    fn add(&mut self, other: &Self) {
        self.varying += other.varying;
        self.constant += other.constant;
        self.constant_trivial += other.constant_trivial;
        self.single += other.single;
        self.keys_only += other.keys_only;
        self.not_recorded += other.not_recorded;
    }

    /// In one line: `right by strength: 20 varying, 2 constant (1 of them only 0, 1, 100 or
    /// missing), 1 single row, 1 keys only` (`, 3 not recorded` when some are).
    #[must_use]
    pub fn line(&self) -> String {
        let mut line = format!(
            "right by strength: {} varying, {} constant ({} of them only 0, 1, 100 or missing), \
             {} single row, {} keys only",
            self.varying, self.constant, self.constant_trivial, self.single, self.keys_only
        );
        if self.not_recorded > 0 {
            line.push_str(&format!(", {} not recorded", self.not_recorded));
        }
        line
    }
}

/// Where a worksheet stands in the truth table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// Ready and right.
    Pass,
    /// Ready and wrong.
    Fail,
    /// Ready, and Fabric refused its query.
    Refused,
    /// Ready and not judged.
    NotJudged,
    /// Ready, G1 passes, and the tooltips were not evaluated.
    TooltipsNotJudged,
    /// Ready from the workbook, blocked by what the run found.
    BlockedAtRun,
    /// Not ready: on the app's dashboards and not planned, for what the workbook shows.
    BlockedAtPlan,
    /// Not ready otherwise.
    NotReady,
}

impl Verdict {
    /// As the truth table names it.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pass => "pass",
            Self::Fail => "fail",
            Self::Refused => "refused",
            Self::NotJudged => "notJudged",
            Self::TooltipsNotJudged => "tooltipsNotJudged",
            Self::BlockedAtRun => "blockedAtRun",
            Self::BlockedAtPlan => "blockedAtPlan",
            Self::NotReady => "notReady",
        }
    }
}

/// Whether a planning construct is one only a run can find: it is decided by the staged data's
/// statistics (`caseVariants`: text keys that differ only in case; `statistics`: a statistic the
/// staged copy's statistics do not hold), not by the workbook.
#[must_use]
pub fn found_by_run(construct: &str) -> bool {
    construct == "caseVariants" || construct == "statistics" || held_by_run(construct)
}

/// Whether a planning construct is one a run finds in a planned worksheet's result, after its
/// query ran (`geocode`: a map whose members the two sides place differently, or, without
/// Tableau's points, any of whose marks names a place the gazetteer does not place
/// ([`rfm_pipeline::geo::held`]); `textExtremeUndecided`: the query
/// refused because a FIXED MIN or MAX of text holds more than one text in a partition of the
/// staged data; `areaPaddingNeeded`: the query refused because an area chart it does not pad
/// lacks a pairing of axis value and series that Tableau pads; `domainCompletionNeeded`: the
/// query refused because a table calculation that depends on positions runs over a domain
/// Tableau completes and the staged data lacks a combination of its members), or the run's own
/// [`crate::data::DATA_STOPPED`] (the data path stopped after
/// planning it and before its query ran): the worksheet is planned and drawn, and held back,
/// blocked at run.
#[must_use]
pub fn held_by_run(construct: &str) -> bool {
    construct == "geocode"
        || construct == "textExtremeUndecided"
        || construct == "areaPaddingNeeded"
        || construct == "domainCompletionNeeded"
        || construct == crate::data::DATA_STOPPED
}

/// The constructs a run found in a planned worksheet's result that hold it back
/// ([`held_by_run`]), joined with `+`; None when there are none or it is not planned.
#[must_use]
pub fn held(sheet: &WorksheetScore) -> Option<String> {
    if !sheet.planned {
        return None;
    }
    let held: BTreeSet<&str> = sheet
        .blockers
        .iter()
        .filter_map(|b| construct_of(b))
        .filter(|(lane, construct)| *lane == "data" && held_by_run(construct))
        .map(|(_, construct)| construct)
        .collect();
    (!held.is_empty()).then(|| held.into_iter().collect::<Vec<_>>().join("+"))
}

/// A worksheet's place in the truth table, and its cause when it is ready and not right or
/// blocked at plan. A scorecard written before runs named G1's cause gives `fail` or
/// `notEvaluable` for it, and counts a query Fabric refused as not judged (`notRun`).
/// When the worksheet's own G1 passed, a failure of its fused query decides its verdict.
#[must_use]
pub fn verdict(sheet: &WorksheetScore) -> (Verdict, Option<String>) {
    if let Some(outcome) = run_verdict(sheet) {
        return outcome;
    }
    if has_mark_window(sheet) {
        return (Verdict::Fail, Some("markWindow".to_owned()));
    }
    match tooltips_cause(sheet) {
        None => (Verdict::Pass, None),
        Some(cause) if cause == "differing" => (Verdict::Fail, Some("tooltips".to_owned())),
        Some(cause) if cause == "appShowsNone" => {
            (Verdict::Fail, Some("tooltips:appShowsNone".to_owned()))
        }
        Some(cause) => (Verdict::TooltipsNotJudged, Some(cause)),
    }
}

fn run_verdict(sheet: &WorksheetScore) -> Option<(Verdict, Option<String>)> {
    let drawn = sheet.component.is_some()
        && sheet
            .layer
            .as_deref()
            .is_some_and(|layer| layer != "placeholder");
    if !drawn {
        return Some(match blocked_at_plan(sheet) {
            Some(constructs) => (Verdict::BlockedAtPlan, Some(constructs)),
            None => (Verdict::NotReady, None),
        });
    }
    // `geocode` is found only once a query ran; `dataStopped` holds one that never had DAX.
    if sheet.planned
        && let Some(held) = held(sheet)
    {
        return Some((Verdict::BlockedAtRun, Some(held)));
    }
    if sheet.planned && sheet.dax {
        let cause = |fallback: &str| {
            Some(
                sheet
                    .g1_cause
                    .clone()
                    .unwrap_or_else(|| fallback.to_owned()),
            )
        };
        return Some(match sheet.g1 {
            Some(GateOutcome::Pass) if sheet.fused_failure.is_some() => {
                let class = sheet.fused_failure.clone();
                if class.as_deref() == Some("queryTimedOut") {
                    (Verdict::Fail, class)
                } else {
                    (Verdict::Refused, class)
                }
            }
            Some(GateOutcome::Pass) => return None,
            Some(GateOutcome::Fail) if sheet.g1_cause.as_deref() == Some("queryMemoryLimit") => {
                (Verdict::Refused, cause("queryMemoryLimit"))
            }
            Some(GateOutcome::Fail) => (Verdict::Fail, cause("fail")),
            Some(GateOutcome::NotEvaluable) => (Verdict::NotJudged, cause("notEvaluable")),
            None if sheet.g1_cause.as_deref() == Some("queryError") => {
                (Verdict::Refused, cause("queryError"))
            }
            None => (Verdict::NotJudged, cause("notRun")),
        });
    }
    let data: BTreeSet<&str> = sheet
        .blockers
        .iter()
        .filter_map(|b| construct_of(b))
        .filter(|(lane, _)| *lane == "data")
        .map(|(_, construct)| construct)
        .collect();
    if !sheet.planned && !data.is_empty() && data.iter().all(|c| found_by_run(c)) {
        let constructs: Vec<&str> = data.into_iter().collect();
        return Some((Verdict::BlockedAtRun, Some(constructs.join("+"))));
    }
    Some(match blocked_at_plan(sheet) {
        Some(constructs) => (Verdict::BlockedAtPlan, Some(constructs)),
        None => (Verdict::NotReady, None),
    })
}

fn has_mark_window(sheet: &WorksheetScore) -> bool {
    sheet.tooltips.as_ref().is_some_and(|t| {
        t.fixture
            .iter()
            .chain(&t.live)
            .any(|line| line.outside_window > 0)
    })
}

fn query_not_run(sheet: &WorksheetScore) -> bool {
    match run_verdict(sheet) {
        Some((
            Verdict::BlockedAtPlan | Verdict::BlockedAtRun | Verdict::NotReady | Verdict::Refused,
            _,
        )) => true,
        Some((Verdict::NotJudged, Some(cause))) => {
            matches!(cause.as_str(), "notRun" | "queryError")
        }
        _ => false,
    }
}

/// The planning constructs of a worksheet on the app's dashboards that the plan blocks for what
/// the workbook shows, joined with `+`; None when it is planned, not on the app, blocked only by
/// what the run found, or has no plan to be blocked by (the data path stopped before planning).
fn blocked_at_plan(sheet: &WorksheetScore) -> Option<String> {
    if sheet.planned || sheet.component.is_none() {
        return None;
    }
    let data: BTreeSet<&str> = sheet
        .blockers
        .iter()
        .filter_map(|b| construct_of(b))
        .filter(|(lane, _)| *lane == "data")
        .map(|(_, construct)| construct)
        .collect();
    if data.is_empty() || data.iter().all(|c| found_by_run(c)) {
        return None;
    }
    Some(data.into_iter().collect::<Vec<_>>().join("+"))
}

impl Truth {
    /// The truth table of one run's worksheets.
    #[must_use]
    pub fn of(card: &RunScorecard) -> Self {
        let mut t = Self::default();
        for sheet in &card.worksheets {
            let (verdict, cause) = verdict(sheet);
            // Right is G1 alone: a right worksheet whose tooltips differ or were not compared
            // counts by its strength too.
            if matches!(
                verdict,
                Verdict::Pass | Verdict::Fail | Verdict::TooltipsNotJudged
            ) && sheet.g1 == Some(GateOutcome::Pass)
                && sheet.fused_failure.is_none()
            {
                t.strength.count(sheet.g1_evidence);
            }
            match verdict {
                Verdict::Pass => t.pass += 1,
                Verdict::Fail => t.fail += 1,
                Verdict::Refused => t.refused += 1,
                Verdict::NotJudged => t.not_judged += 1,
                Verdict::TooltipsNotJudged => t.tooltips_not_judged += 1,
                Verdict::BlockedAtRun => t.blocked_at_run += 1,
                Verdict::BlockedAtPlan => t.blocked_at_plan += 1,
                Verdict::NotReady => match sheet.g1 {
                    Some(GateOutcome::Pass) => t.others_pass += 1,
                    Some(GateOutcome::Fail) => t.others_fail += 1,
                    _ => {}
                },
            }
            if !matches!(verdict, Verdict::NotReady | Verdict::BlockedAtPlan) {
                t.ready += 1;
            }
            if let Some(cause) = cause {
                *t.causes
                    .entry(format!("{} {cause}", verdict.as_str()))
                    .or_default() += 1;
            }
            if let Some(domains) = &sheet.domains {
                t.domains.count(domains);
            }
        }
        t
    }

    fn add(&mut self, other: &Self) {
        self.ready += other.ready;
        self.pass += other.pass;
        self.fail += other.fail;
        self.refused += other.refused;
        self.not_judged += other.not_judged;
        self.tooltips_not_judged += other.tooltips_not_judged;
        self.blocked_at_run += other.blocked_at_run;
        self.blocked_at_plan += other.blocked_at_plan;
        self.others_pass += other.others_pass;
        self.others_fail += other.others_fail;
        for (cause, n) in &other.causes {
            *self.causes.entry(cause.clone()).or_default() += n;
        }
        self.strength.add(&other.strength);
        self.domains.add(&other.domains);
    }

    /// In one line: `ready 30: 24 pass, 0 fail, 0 refused, 2 not judged, 1 tooltips not judged,
    /// 3 blocked at run; 3 blocked at plan` (the last only when some are).
    #[must_use]
    pub fn line(&self) -> String {
        let mut line = format!(
            "ready {}: {} pass, {} fail, {} refused, {} not judged, {} tooltips not judged, {} \
             blocked at run",
            self.ready,
            self.pass,
            self.fail,
            self.refused,
            self.not_judged,
            self.tooltips_not_judged,
            self.blocked_at_run,
        );
        if self.blocked_at_plan > 0 {
            line.push_str(&format!("; {} blocked at plan", self.blocked_at_plan));
        }
        line
    }
}

/// The headline for the batch's log, after the truth table: the worksheets by class with the
/// unserved states and the not-evaluated worksheets by cause, then the wholly migrated workbooks.
#[must_use]
pub fn headline_lines(p: &Portfolio) -> Vec<String> {
    let w = &p.worksheets;
    let mut lines = vec![w.line()];
    if !p.unserved.is_empty() {
        let causes: Vec<String> = p
            .unserved
            .iter()
            .map(|u| format!("{} {} ({} worksheets)", u.cause, u.states, u.worksheets))
            .collect();
        lines.push(format!(
            "  unserved by cause, every worksheet: {}",
            causes.join(", ")
        ));
    }
    if !w.not_evaluated_causes.is_empty() {
        let mut causes: Vec<(&String, &usize)> = w.not_evaluated_causes.iter().collect();
        causes.sort_by(|a, b| b.1.cmp(a.1).then_with(|| a.0.cmp(b.0)));
        let causes: Vec<String> = causes.iter().map(|(c, n)| format!("{c} {n}")).collect();
        lines.push(format!("  not evaluated by cause: {}", causes.join(", ")));
    }
    let t = &w.tooltips;
    if t.agreeing + t.switched_off + t.differing + t.not_evaluated > 0 {
        lines.push(format!("  {}", t.line()));
    }
    if !t.causes.is_empty() {
        let mut causes: Vec<(&String, &usize)> = t.causes.iter().collect();
        causes.sort_by(|a, b| b.1.cmp(a.1).then_with(|| a.0.cmp(b.0)));
        let causes: Vec<String> = causes.iter().map(|(c, n)| format!("{c} {n}")).collect();
        lines.push(format!(
            "  tooltips not evaluated by cause: {}",
            causes.join(", ")
        ));
    }
    if let Some(m) = &p.migrated {
        lines.extend(m.lines(p.portfolio_rows()));
    }
    lines
}

/// The truth table for the batch's log: the totals, then each workbook, then the causes.
#[must_use]
pub fn truth_lines(p: &Portfolio) -> Vec<String> {
    let mut lines = vec![format!("truth: {}", p.truth.line())];
    if !p.truth.strength.is_empty() {
        lines.push(format!("  {}", p.truth.strength.line()));
    }
    if !p.truth.domains.is_empty() {
        lines.push(format!("  {}", p.truth.domains.line()));
    }
    if let Some(c) = &p.controls {
        let n = p.rows.iter().filter(|r| r.control).count();
        lines.push(format!("  controls ({n} workbooks, apart): {}", c.line()));
    }
    if p.truth.others_pass + p.truth.others_fail > 0 {
        lines.push(format!(
            "  not ready, judged anyway: {} pass, {} fail",
            p.truth.others_pass, p.truth.others_fail
        ));
    }
    for row in &p.rows {
        let id = if row.control {
            format!("{} (control)", row.id)
        } else {
            row.id.clone()
        };
        let throttled = if row.throttled.is_empty() {
            String::new()
        } else {
            " [throttled]".to_owned()
        };
        match &row.truth {
            Some(t) if !t.domains.is_empty() => lines.push(format!(
                "  {id}: {}; {}{throttled}",
                t.line(),
                t.domains.judged_line()
            )),
            Some(t) => lines.push(format!("  {id}: {}{throttled}", t.line())),
            None => lines.push(format!("  {id}: no scorecard{throttled}")),
        }
    }
    let mut causes: Vec<(&String, &usize)> = p.truth.causes.iter().collect();
    causes.sort_by(|a, b| b.1.cmp(a.1).then_with(|| a.0.cmp(b.0)));
    for (cause, n) in causes {
        lines.push(format!("  cause {cause}: {n}"));
    }
    lines
}

/// The name of the batch's per-worksheet truth table, beside `portfolio.json`.
pub const TRUTH_SHEETS: &str = "truth.json";

/// The version of [`TruthSheets`]. 2: each row says what it was judged on ([`TruthSheet::judged`]).
/// 3: the tooltip columns ([`TruthSheet::tooltips`]); a row of an earlier table has them unrecorded.
/// 4: how a failed row's query failed ([`TruthSheet::failure`]).
/// 5: the strength of a G1 pass ([`TruthSheet::strength`]); a row of an earlier table has it
/// not recorded.
/// 6: the filter controls by the domain gate ([`TruthSheet::domains`]); absent on a row of an
/// earlier table, and on a row whose scorecard is of version 5 or earlier (not run).
/// 7: the rules that judged a row ([`crate::judged::Judged::rules`]), the rows this batch did
/// not run ([`TruthSheet::carried`]), and the program's own rules with the count of rows judged
/// under others ([`TruthSheets::rules`], [`TruthSheets::under_other_rules`]).
pub const TRUTH_SHEETS_VERSION: u32 = 7;

/// The truth table worksheet by worksheet (`truth.json`): one row per worksheet of every
/// workbook that left a scorecard, in the manifest's order, then the scorecard's. What a
/// regression suite over a batch reads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TruthSheets {
    /// [`TRUTH_SHEETS_VERSION`].
    pub version: u32,
    /// The [`crate::rules::print`] of the rules of the program that wrote the table; absent on
    /// a table of version 6 or earlier.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rules: Option<String>,
    /// Rows judged under other rules than [`Self::rules`] (carried from a run of another
    /// version of a gate), and rows whose rules were not recorded: `[other, unrecorded]`.
    #[serde(default)]
    pub under_other_rules: [usize; 2],
    /// The worksheets.
    pub rows: Vec<TruthSheet>,
}

/// One worksheet in the truth table.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TruthSheet {
    /// The workbook's manifest id.
    pub workbook: String,
    /// The worksheet.
    pub worksheet: String,
    /// Its place in the truth table ([`Verdict::as_str`]).
    pub verdict: String,
    /// Its class ([`Class::as_str`]).
    pub class: String,
    /// Whether it is ready.
    pub ready: bool,
    /// Whether the data path planned it.
    pub planned: bool,
    /// Whether its query module carries generated DAX.
    pub dax: bool,
    /// The library layer it is drawn with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer: Option<String>,
    /// G1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub g1: Option<GateOutcome>,
    /// G4a in fixture mode.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub g4a_fixture: Option<GateOutcome>,
    /// G4a in live mode.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub g4a_live: Option<GateOutcome>,
    /// The live-data check.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live_data: Option<GateOutcome>,
    /// How its query failed, when it did ([`failure_class`]): `refused` (a runtime guard
    /// refused to answer: the app shows no value, not a wrong one), `queryTimedOut`,
    /// `queryMemoryLimit`, `queryError`, or `wrongValues` (G1 compared its rows and they differ).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<String>,
    /// When G1 passed, how much the pass shows (`varying`, `constant`, `single`, `keysOnly`:
    /// [`Strength`]), the strongest of the saved state and the live filter scenarios that G1
    /// passed in; absent when G1 did not pass or the strength was not recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub strength: Option<Strength>,
    /// On a `constant` strength only: every constant is 0, 1, 100 or missing.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub strength_trivial: bool,
    /// Why it is not right, in one word: the truth table's cause (G1's cause, or the planning
    /// constructs that block it at plan or at run), else G1's cause when it was judged anyway.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// The reason's detail, in one line: what G1 or the query said, or for a worksheet blocked
    /// at plan or at run its data blockers' messages, joined with `; `.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// Whether it reads Tableau's clock.
    pub reads_clock: bool,
    /// Its tooltips' status (`agreeing`, `switchedOff`, `differing`, `notEvaluated`); absent
    /// when its scorecard does not record them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tooltips: Option<String>,
    /// Why its tooltips do not pass: `differing`, or the reason they were not evaluated
    /// (`unrecorded` for a scorecard before version 5).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tooltips_cause: Option<String>,
    /// Distinct tooltips compared, and of them agreeing: `[compared, agreeing]`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tooltips_compared: Option<[u32; 2]>,
    /// Marks unpaired, and of them outside the app's window: `[unpaired, outside_window]`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tooltips_unpaired: Option<[u32; 2]>,
    /// Its filter controls by the domain gate, counted in filter controls: the outcome, the
    /// compared ones by the rule that decided (`a`, `b`, `c`), the others by cause. Apart from
    /// G1: its verdict is G1's alone. Absent when it has no control, and when its scorecard is
    /// of version 5 or earlier (the gate did not run), never "not evaluable" for that.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub domains: Option<SheetDomains>,
    /// When the capture its run gated against was taken.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub captured_at: Option<String>,
    /// Its workbook is a control, counted apart.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub control: bool,
    /// This batch did not run it: its verdict is carried from an earlier run (a batch with
    /// `--only`, or a run whose key had not changed), judged under the rules in
    /// [`Self::judged`].
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub carried: bool,
    /// What it was judged on: the row is stale when main would send something else
    /// ([`crate::judged::stale`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub judged: Option<crate::judged::Judged>,
}

impl TruthSheet {
    /// The row of one worksheet of a run's scorecard.
    #[must_use]
    pub fn of(workbook: &str, sheet: &WorksheetScore, card: &RunScorecard) -> Self {
        let (verdict, cause) = verdict(sheet);
        let blocked = matches!(verdict, Verdict::BlockedAtPlan | Verdict::BlockedAtRun);
        let lines = |lane: Option<&str>| -> Option<String> {
            let lines: Vec<&str> = sheet
                .blockers
                .iter()
                .filter(|b| construct_of(b).is_some_and(|(l, _)| lane.is_none_or(|lane| l == lane)))
                .map(String::as_str)
                .collect();
            (!lines.is_empty()).then(|| lines.join("; "))
        };
        // Not ready and not blocked at plan: not drawn, or drawn without a query.
        let (cause, detail) = if blocked {
            (cause, lines(Some("data")))
        } else if verdict == Verdict::NotReady {
            let (why, what) = if sheet.layer.is_none() {
                ("notDrawn", "the app draws no component for it")
            } else {
                ("noQuery", "its query module has no generated DAX")
            };
            let constructs: BTreeSet<&str> = sheet
                .blockers
                .iter()
                .filter_map(|b| construct_of(b).map(|(_, c)| c))
                .collect();
            let reason = if constructs.is_empty() {
                why.to_owned()
            } else {
                constructs.into_iter().collect::<Vec<_>>().join("+")
            };
            (Some(reason), lines(None).or_else(|| Some(what.to_owned())))
        } else if verdict == Verdict::TooltipsNotJudged
            || (verdict == Verdict::Fail
                && cause.as_deref().is_some_and(|c| c.starts_with("tooltips")))
        {
            let detail = sheet.tooltips.as_ref().and_then(|t| t.line.detail.clone());
            (cause, detail)
        } else if sheet.g1 == Some(GateOutcome::Pass) && sheet.fused_failure.is_some() {
            (cause, sheet.fused_detail.clone())
        } else {
            (cause, sheet.g1_detail.clone())
        };
        Self {
            workbook: workbook.to_owned(),
            worksheet: sheet.worksheet.clone(),
            verdict: verdict.as_str().to_owned(),
            class: classify(sheet, card).as_str().to_owned(),
            ready: !matches!(verdict, Verdict::NotReady | Verdict::BlockedAtPlan),
            planned: sheet.planned,
            dax: sheet.dax,
            layer: sheet.layer.clone(),
            g1: sheet.g1,
            g4a_fixture: sheet.g4a_fixture,
            g4a_live: sheet.g4a_live,
            live_data: sheet.live_data,
            failure: failure_class(sheet).map(str::to_owned),
            strength: sheet.g1_evidence.map(|e| e.strength),
            strength_trivial: sheet.g1_evidence.is_some_and(|e| e.trivial),
            reason: cause.or_else(|| sheet.g1_cause.clone()),
            detail,
            reads_clock: sheet.reads_clock,
            tooltips: sheet
                .tooltips
                .as_ref()
                .map(|t| t.line.status.as_str().to_owned()),
            tooltips_cause: tooltips_cause(sheet),
            tooltips_compared: sheet
                .tooltips
                .as_ref()
                .map(|t| [t.line.compared, t.line.agreeing]),
            tooltips_unpaired: sheet.tooltips.as_ref().and_then(|t| {
                let counts = [t.line.unpaired, t.line.outside_window];
                (counts != [0, 0]).then_some(counts)
            }),
            domains: sheet.domains.clone(),
            captured_at: card.captured_at.clone(),
            control: false,
            carried: false,
            judged: Some(crate::judged::Judged::of(sheet, card)),
        }
    }
}

/// How a worksheet's query failed, as its truth row names it: the data path's failure class
/// (`refused`, `queryTimedOut`, `queryMemoryLimit`), `queryError` when Fabric answered with an
/// error, or `wrongValues` when G1 compared the rows and failed. None when nothing failed or G1
/// could not judge. When the worksheet's own G1 passed, its fused query's failure takes priority.
#[must_use]
pub fn failure_class(sheet: &WorksheetScore) -> Option<&'static str> {
    if sheet.g1 == Some(GateOutcome::Pass)
        && let Some(f) = sheet.fused_failure.as_deref()
    {
        return Some(match f {
            "queryMemoryLimit" => "queryMemoryLimit",
            "queryTimedOut" => "queryTimedOut",
            _ => "queryError",
        });
    }
    match sheet.g1_cause.as_deref() {
        Some("refused") => Some("refused"),
        Some("queryTimedOut") => Some("queryTimedOut"),
        Some("queryMemoryLimit") => Some("queryMemoryLimit"),
        Some("queryError") => Some("queryError"),
        _ if sheet.g1 == Some(GateOutcome::Fail) => Some("wrongValues"),
        _ => None,
    }
}

/// The batch's truth table worksheet by worksheet, from the scorecards its rows name in `out`.
#[must_use]
pub fn truth_sheets(out: &Path, rows: &[Row]) -> TruthSheets {
    let rows: Vec<TruthSheet> = rows
        .iter()
        .filter_map(|row| {
            let path = out.join(row.scorecard.as_deref()?);
            let card: RunScorecard = util::read_json(&path).ok()?;
            Some(
                card.worksheets
                    .iter()
                    .map(|sheet| TruthSheet {
                        control: row.control,
                        carried: row.reused,
                        ..TruthSheet::of(&row.id, sheet, &card)
                    })
                    .collect::<Vec<_>>(),
            )
        })
        .flatten()
        .collect();
    let rules = crate::rules::this_print();
    let mut under_other_rules = [0, 0];
    for row in &rows {
        match row.judged.as_ref().map(|j| j.rules.as_str()) {
            Some(r) if r == rules => {}
            None | Some(crate::judged::UNKNOWN) => under_other_rules[1] += 1,
            Some(_) => under_other_rules[0] += 1,
        }
    }
    TruthSheets {
        version: TRUTH_SHEETS_VERSION,
        rules: Some(rules),
        under_other_rules,
        rows,
    }
}

/// Workbooks by result.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Results {
    /// Passed.
    pub passed: usize,
    /// Passed with accepted deviations: not a pass.
    pub passed_with_accepted_deviations: usize,
    /// Passed, not fully evaluated (nothing failed, but a gate lacked an input the user can
    /// give): not a pass.
    #[serde(default)]
    pub passed_not_fully_evaluated: usize,
    /// Failed: the run finished and its scorecard fails. A run that did not finish is not counted
    /// here.
    pub failed: usize,
    /// Did not finish: the run left no scorecard that can be read, or its directory holds a run
    /// that was cut off ([`crate::unfinished`]). Neither judged nor failed; counted apart from
    /// the four results above.
    pub did_not_finish: usize,
}

/// Worksheet counts.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Worksheets {
    /// Visible worksheets.
    pub visible: usize,
    /// With a planned query.
    pub planned: usize,
    /// With a query module that carries generated DAX.
    pub with_query: usize,
    /// Drawn by a component (not a placeholder).
    pub drawn: usize,
    /// Drawn as a placeholder.
    pub placeholders: usize,
    /// Passing: planned, with a query, drawn whole, passing G1, G4a in both modes and the
    /// live-data check, with a complete query module (or none), its tooltips compared and
    /// agreeing (or switched off on both sides).
    pub passing: usize,
    /// Passing with states unserved by name: passing in every state the query module serves, the
    /// module partial (it refuses the rest by name, each a failed check of the modules gate).
    #[serde(default)]
    pub passing_unserved: usize,
    /// The unserved states (the modules gate's conditions) of the worksheets passing with states
    /// unserved by name.
    #[serde(default)]
    pub unserved_states: usize,
    /// Failing only checks a named person accepted (unserved states aside).
    pub accepted: usize,
    /// Failing: not planned, without a query, a placeholder, drawn without part of it, or failing
    /// a check.
    pub failing: usize,
    /// Neither: nothing fails, but a check could not be evaluated.
    pub not_evaluated: usize,
    /// The not-evaluated worksheets by cause, each under its first check not evaluated, in the
    /// order G1, G4a fixture, G4a live, live data: `g1 clockZoneUndecided`, `g4a live notRun`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub not_evaluated_causes: BTreeMap<String, usize>,
    /// Passing in every other check, the tooltips not evaluated: never counted as passing.
    #[serde(default)]
    pub passing_tooltips_unjudged: usize,
    /// Every worksheet's tooltip line, counted.
    #[serde(default)]
    pub tooltips: TooltipCounts,
}

/// The worksheets' tooltip lines, counted: what a run must not be able to miss.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TooltipCounts {
    /// Compared, and every tooltip agrees.
    pub agreeing: usize,
    /// Switched off in the workbook, and none in the app.
    pub switched_off: usize,
    /// A tooltip differs.
    pub differing: usize,
    /// Tableau showed tooltips and the app shows none.
    #[serde(default)]
    pub app_shows_none: usize,
    /// Not compared (including worksheets whose scorecard does not record tooltips).
    pub not_evaluated: usize,
    /// The not-evaluated worksheets by reason (`hoverMissed`, `noEvidence`, `notDrawn`,
    /// `unrecorded`, …).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub causes: BTreeMap<String, usize>,
    /// Distinct tooltips compared over every worksheet.
    pub compared: usize,
    /// Of them, agreeing.
    pub compared_agreeing: usize,
    /// Shown samples with no tie to an app mark or tooltip.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub unpaired: usize,
    /// Of the unpaired samples, marks in the app's rows but outside its visible window.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub outside_window: usize,
}

impl TooltipCounts {
    fn count(&mut self, sheet: &WorksheetScore) {
        use rfm_ir::gates::TooltipsStatus as S;
        let tooltips = sheet.tooltips.as_ref();
        if let Some(t) = tooltips {
            self.unpaired += t.line.unpaired as usize;
            self.outside_window += t.line.outside_window as usize;
        }
        if query_not_run(sheet) {
            self.not_evaluated += 1;
            *self.causes.entry("queryNotRun".to_owned()).or_default() += 1;
            return;
        }
        let Some(t) = tooltips else {
            self.not_evaluated += 1;
            *self.causes.entry("unrecorded".to_owned()).or_default() += 1;
            return;
        };
        match t.line.status {
            S::Agreeing => self.agreeing += 1,
            S::SwitchedOff => self.switched_off += 1,
            S::Differing => self.differing += 1,
            S::AppShowsNone => self.app_shows_none += 1,
            S::NotEvaluated => {
                self.not_evaluated += 1;
                if let Some(cause) = t.cause() {
                    *self.causes.entry(cause).or_default() += 1;
                }
            }
        }
        self.compared += t.line.compared as usize;
        self.compared_agreeing += t.line.agreeing as usize;
    }

    fn add(&mut self, other: &Self) {
        self.agreeing += other.agreeing;
        self.switched_off += other.switched_off;
        self.differing += other.differing;
        self.app_shows_none += other.app_shows_none;
        self.not_evaluated += other.not_evaluated;
        self.compared += other.compared;
        self.compared_agreeing += other.compared_agreeing;
        self.unpaired += other.unpaired;
        self.outside_window += other.outside_window;
        for (cause, n) in &other.causes {
            *self.causes.entry(cause.clone()).or_default() += n;
        }
    }

    /// In one line: `tooltips, worksheets: 40 agreeing, 2 switched off, 3 differing, 1 app shows
    /// none, 12 not evaluated; 180 of 185 tooltips compared agree; 8 unpaired (2 outside the app's
    /// window)`.
    #[must_use]
    pub fn line(&self) -> String {
        format!(
            "tooltips, worksheets: {} agreeing, {} switched off, {} differing, {} app shows none, \
             {} not evaluated; \
             {} of {} tooltips compared agree; {} unpaired ({} outside the app's window)",
            self.agreeing,
            self.switched_off,
            self.differing,
            self.app_shows_none,
            self.not_evaluated,
            self.compared_agreeing,
            self.compared,
            self.unpaired,
            self.outside_window,
        )
    }
}

/// Why a worksheet's tooltips keep it from passing: `differing`, or why they were not evaluated
/// (`unrecorded` when its scorecard predates the tooltip line); `None` when they pass.
#[must_use]
pub fn tooltips_cause(sheet: &WorksheetScore) -> Option<String> {
    if query_not_run(sheet) {
        return Some("queryNotRun".to_owned());
    }
    match &sheet.tooltips {
        Some(t) => t.cause(),
        None => Some("unrecorded".to_owned()),
    }
}

impl Worksheets {
    /// The classes in one line: `worksheets 113: 56 passing, 33 passing with 40 states unserved
    /// by name, 4 passing with tooltips not evaluated, 0 accepted, 16 failing, 4 not evaluated`.
    #[must_use]
    pub fn line(&self) -> String {
        format!(
            "worksheets {}: {} passing, {} passing with {} states unserved by name, {} passing \
             with tooltips not evaluated, {} accepted, {} failing, {} not evaluated",
            self.visible,
            self.passing,
            self.passing_unserved,
            self.unserved_states,
            self.passing_tooltips_unjudged,
            self.accepted,
            self.failing,
            self.not_evaluated
        )
    }
}

/// A construct and how much it affects.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConstructCount {
    /// Which side it blocks: `data` (planning) or `drawing`.
    pub lane: String,
    /// The construct.
    pub construct: String,
    /// In [`Portfolio::blockers`], the worksheets it blocks; in [`Portfolio::placeholders`], the
    /// placeholders drawn for it, which are not all worksheets (a filter or parameter control, an
    /// image, a sheet's query).
    pub count: usize,
    /// Workbooks.
    pub workbooks: usize,
}

/// Failed checks of one gate in one mode.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GateChecks {
    /// The gate and mode, as the scorecard names it.
    pub gate: String,
    /// Failed checks, as the scorecard lists them: one per subject and kind of failure, not one per
    /// finding. For the layout gate (G4b), a zone's issues of one kind are one check, a dashboard's
    /// console errors are one more (they are not zone issues), and so is a page that threw; so the
    /// count need not equal the zone issues in `reports/g4b.<mode>.json`.
    pub checks: usize,
    /// Of them, accepted as deviations.
    pub accepted: usize,
    /// Workbooks with one.
    pub workbooks: usize,
    /// Of them, for the modules gate: the unserved states of partial modules, which the
    /// scorecard counts as failed checks and the modules report (`reports/modules.json`) does not
    /// list; the rest are the report's conformance failures.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub unserved: usize,
}

#[allow(clippy::trivially_copy_pass_by_ref)]
const fn is_zero(n: &usize) -> bool {
    *n == 0
}

/// One gate in one mode over the workbooks.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GateWorkbooks {
    /// The gate and mode, as the scorecard names it.
    pub gate: String,
    /// Workbooks it passed.
    pub passed: usize,
    /// Workbooks it failed.
    pub failed: usize,
    /// Workbooks it could not judge.
    pub not_evaluable: usize,
    /// Workbooks whose run did not run it.
    pub not_run: usize,
    /// Why it could not judge, by reason (G4c's `evidenceAbsent`, …): workbooks.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub reasons: BTreeMap<String, usize>,
}

/// Query modules by completeness.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Modules {
    /// Complete: serve every state.
    pub complete: usize,
    /// Partial: serve the saved state and name what they cannot serve.
    pub partial: usize,
}

/// One workbook, wholly migrated or not ([`rfm_ir::reach`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Wholly {
    /// Wholly migrated: a complete app (no placeholder, no omission) that shows every app
    /// worksheet (on a dashboard, in a tooltip, as a tab) planned with a generated query, and the
    /// tooltips of every one the app draws on a page (a dashboard's or its own) compared and
    /// agreeing (or switched off).
    pub wholly: bool,
    /// A complete app, and every worksheet of the data plan planned.
    pub plan_wholly: bool,
    /// Wholly migrated and proven: every app worksheet also passes G1, and the run left no gate
    /// unevaluated for want of an input the user can give.
    pub proven: bool,
    /// The app's worksheets.
    pub worksheets: usize,
    /// Of them, planned with a generated query.
    pub planned: usize,
    /// What holds it back, by cause ([`rfm_ir::reach::Migrated::causes`]).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub causes: BTreeMap<String, usize>,
}

impl Wholly {
    /// From a run's scorecard, when the run planned the app.
    #[must_use]
    pub fn of(card: &RunScorecard) -> Option<Self> {
        let mut m = card.migrated.clone()?;
        // A scorecard before version 5 did not record tooltips: they hold the workbook back.
        if card.version < 5 {
            let unrecorded: BTreeMap<String, Option<String>> = card
                .worksheets
                .iter()
                .map(|w| (w.worksheet.clone(), Some("unrecorded".to_owned())))
                .collect();
            let held: BTreeSet<String> = card
                .worksheets
                .iter()
                .filter(|w| !(w.planned && w.dax))
                .map(|w| w.worksheet.clone())
                .collect();
            // A worksheet reached only as a tab had a page unless the card holds it back as a
            // standalone sheet; when some did and some did not, the workbook is held anyway.
            let pages: BTreeSet<String> = if m.causes.contains_key(rfm_ir::reach::STANDALONE_SHEET)
            {
                BTreeSet::new()
            } else {
                m.worksheets.iter().map(|w| w.name.clone()).collect()
            };
            m.hold_tooltips(&unrecorded, &held, &pages);
        }
        let m = &m;
        let wholly = m.wholly();
        let proven = wholly
            && crate::score::unevaluated_of(card).is_empty()
            && m.worksheets.iter().all(|a| {
                card.worksheets
                    .iter()
                    .any(|w| w.worksheet == a.name && w.g1 == Some(GateOutcome::Pass))
            });
        Some(Self {
            wholly,
            plan_wholly: m.plan_wholly(),
            proven,
            worksheets: m.worksheets.len(),
            planned: m.planned,
            causes: m.causes.clone(),
        })
    }

    /// The one cause that holds it back, when there is exactly one: `totals: 3`.
    #[must_use]
    pub fn sole_cause(&self) -> Option<String> {
        match self.causes.iter().collect::<Vec<_>>().as_slice() {
            [(cause, n)] => Some(format!("{cause}: {n}")),
            _ => None,
        }
    }
}

/// Wholly migrated workbooks over the batch: the number reported upward.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Migrated {
    /// Workbooks whose run says (it planned the app).
    pub workbooks: usize,
    /// Wholly migrated (the app's worksheets, tooltips agreeing).
    pub wholly: usize,
    /// A complete app, and every worksheet of the plan planned.
    pub plan_wholly: usize,
    /// Wholly migrated and proven: every app worksheet also passes G1.
    pub proven: usize,
    /// Workbooks held back, by cause.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub causes: BTreeMap<String, usize>,
    /// Workbooks held back by that cause alone: the list each lane wants to read.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub sole_causes: BTreeMap<String, usize>,
}

impl Migrated {
    /// The three lines, named, over `of` workbooks.
    #[must_use]
    pub fn lines(&self, of: usize) -> Vec<String> {
        let ranked = |map: &BTreeMap<String, usize>| {
            let mut v: Vec<(&String, &usize)> = map.iter().collect();
            v.sort_by(|a, b| b.1.cmp(a.1).then_with(|| a.0.cmp(b.0)));
            v.iter()
                .map(|(c, n)| format!("{c} {n}"))
                .collect::<Vec<_>>()
                .join(", ")
        };
        let mut lines = vec![
            format!(
                "wholly migrated (the app's worksheets, tooltips agreeing): {} of {of} workbooks",
                self.wholly
            ),
            format!(
                "every worksheet of the plan also plans (and a complete app): {} of {of}",
                self.plan_wholly
            ),
            format!(
                "wholly migrated and proven (every app worksheet passes G1): {} of {of}",
                self.proven
            ),
        ];
        if !self.causes.is_empty() {
            lines.push(format!(
                "  held back, workbooks by cause: {}",
                ranked(&self.causes)
            ));
        }
        if !self.sole_causes.is_empty() {
            lines.push(format!(
                "  held back by one cause alone: {}",
                ranked(&self.sole_causes)
            ));
        }
        lines
    }
}

/// Unserved states of one cause over the batch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UnservedCount {
    /// The construct serving them needs.
    pub cause: String,
    /// States.
    pub states: usize,
    /// Worksheets.
    pub worksheets: usize,
    /// Workbooks.
    pub workbooks: usize,
}

/// One workbook.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Row {
    /// The manifest id.
    pub id: String,
    /// The workbook file.
    pub workbook: String,
    /// The published view.
    pub view_url: String,
    /// A control ([`crate::batch::Entry::control`]): counted apart from the truth table and the
    /// wholly migrated lines.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub control: bool,
    /// The workspace it was run in, by its name in the manifest, when the manifest names one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<String>,
    /// The result; failed when the run did not finish.
    pub result: RunResult,
    /// The run's exit code.
    pub exit: Option<i32>,
    /// Why the run did not finish.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Whether this batch reused an earlier run.
    pub reused: bool,
    /// The run's wall time, in seconds, when it ran (in this batch or, when reused, an earlier one).
    pub seconds: f64,
    /// Each step's wall seconds, when it ran, was skipped or failed: `run`'s steps by name and
    /// the data path's as `data <step>` (`data stage`, `data derive`, `data model`, …).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub steps: BTreeMap<String, f64>,
    /// Why the run may have been throttled, so that its time or its failure is not read as the
    /// tool's: the data path's throttled queries and refreshes, and the logs that name `429`,
    /// `Too Many Requests` or throttling.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub throttled: Vec<String>,
    /// Its truth table, when the run left a scorecard.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub truth: Option<Truth>,
    /// When the capture its run gated against was taken, when it had one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub captured_at: Option<String>,
    /// Its worksheets.
    pub worksheets: Worksheets,
    /// Its visible worksheets' query modules, when the run reports them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modules: Option<Modules>,
    /// Placeholders by construct.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub placeholders: BTreeMap<String, usize>,
    /// Omissions by construct: one per sheet or dashboard condition.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub omissions: BTreeMap<String, usize>,
    /// Unserved states by the construct serving them needs, over every worksheet: `[states,
    /// worksheets]`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub unserved: BTreeMap<String, [usize; 2]>,
    /// Whether the workbook is wholly migrated, when its run says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub migrated: Option<Wholly>,
    /// Blocked worksheets by construct, `lane construct`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub blockers: BTreeMap<String, usize>,
    /// Failed checks by gate and mode, `[failed, accepted]`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub failed_checks: BTreeMap<String, [usize; 2]>,
    /// Of the modules gate's failed checks, the unserved states of partial modules, each once.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub unserved_checks: usize,
    /// Each gate's outcome by gate and mode: `pass`, `fail`, `notEvaluable` or `notRun`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub gates: BTreeMap<String, String>,
    /// Why a gate could not judge, by gate and mode, when it could not and its card says.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub not_evaluable: BTreeMap<String, Vec<String>>,
    /// The run's failures, in short.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failures: Vec<String>,
    /// The gates its run left unevaluated for want of an input the user can give
    /// ([`crate::score::unevaluated_of`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unevaluated: Vec<rfm_ir::gates::Unevaluated>,
    /// The workspace items its run created, deleted and left, when it says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub items: Option<ItemCounts>,
    /// The scorecard, relative to the batch's output directory.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scorecard: Option<String>,
}

/// Workspace items counted ([`rfm_ir::gates::WorkspaceItems`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ItemCounts {
    /// Created by the run(s).
    pub created: usize,
    /// Created and deleted again before the run ended: job notebooks.
    pub deleted: usize,
    /// The workbooks' own items in the workspace at the end.
    pub left: usize,
    /// `left` by item type (`SemanticModel`, `AppBackend`, `UserDataFunction`, `Notebook`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub left_by_type: BTreeMap<String, usize>,
}

impl ItemCounts {
    /// The counts of one run's record; none when it records nothing.
    #[must_use]
    pub fn of(items: &rfm_ir::gates::WorkspaceItems) -> Option<Self> {
        if items.created.is_empty() && items.deleted.is_empty() && items.left.is_empty() {
            return None;
        }
        let mut left_by_type = BTreeMap::new();
        for item in &items.left {
            let kind = item.split_once(' ').map_or(item.as_str(), |(kind, _)| kind);
            *left_by_type.entry(kind.to_owned()).or_default() += 1;
        }
        Some(Self {
            created: items.created.len(),
            deleted: items.deleted.len(),
            left: items.left.len(),
            left_by_type,
        })
    }

    fn add(&mut self, other: &Self) {
        self.created += other.created;
        self.deleted += other.deleted;
        self.left += other.left;
        for (kind, n) in &other.left_by_type {
            *self.left_by_type.entry(kind.clone()).or_default() += n;
        }
    }
}

/// The lane and construct of a scorecard blocker line: the data path writes `"{code}
/// {construct}: {message}"` (a construct is one camelCase word), the drawing side `"drawing:
/// {construct}"`.
pub fn construct_of(line: &str) -> Option<(&'static str, &str)> {
    if let Some(construct) = line.strip_prefix("drawing: ") {
        return Some(("drawing", construct.trim()));
    }
    let (_, rest) = line.split_once(' ')?;
    let (construct, _) = rest.split_once(':')?;
    let construct = construct.trim();
    (!construct.is_empty() && !construct.contains(' ')).then_some(("data", construct))
}

/// The gate and mode a failed check belongs to, as the scorecard page names it.
fn gate_name(gate: GateId, mode: Option<DataMode>) -> String {
    match mode {
        Some(mode) => format!("{} ({})", gate.label(), mode.as_str()),
        None => gate.label().to_owned(),
    }
}

/// A worksheet's class, worst first: what the portfolio's headline counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Class {
    /// Not built (not planned, no query, a placeholder, drawn without part of it, held back by
    /// what its run found in the result), or a check fails that no person accepted.
    Failing,
    /// Built, and every check that fails (unserved states aside) a named person accepted.
    Accepted,
    /// Built, nothing fails, and a check could not be evaluated.
    NotEvaluated,
    /// Passing in every other check, and the tooltips were not evaluated: never passing.
    PassingTooltipsUnjudged,
    /// Passing in every state the module serves; the rest refused by name.
    PassingUnserved,
    /// Passing, with a complete module (or none).
    Passing,
}

impl Class {
    /// As the comparison names it.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Failing => "failing",
            Self::Accepted => "accepted",
            Self::NotEvaluated => "notEvaluated",
            Self::PassingTooltipsUnjudged => "passingTooltipsUnjudged",
            Self::PassingUnserved => "passingUnserved",
            Self::Passing => "passing",
        }
    }
}

/// Whether a failed check is one of a partial module's unserved states.
fn unserved_check(c: &rfm_ir::gates::FailedCheck) -> bool {
    c.gate == GateId::Modules && c.check.starts_with("module:")
}

/// A worksheet's class.
///
/// Unserved states do not make a worksheet fail: a worksheet right in every state it serves that
/// refuses the rest by name is [`Class::PassingUnserved`], whether or not a person accepted the
/// states (acceptance says what the fleet tolerates, the class what the worksheet is). A worse
/// class wins: unserved states on a failing worksheet are counted, and it stays failing.
///
/// Tooltips: a worksheet passes only when its tooltips were compared and agree, or are switched
/// off on both sides. Tooltips that differ make it fail (accepted when a named person accepted
/// each failing tooltip check of its zones); tooltips not evaluated, on a worksheet that passes
/// everything else, make it [`Class::PassingTooltipsUnjudged`], as does a scorecard before
/// version 5, which does not record them.
#[must_use]
pub fn classify(sheet: &WorksheetScore, card: &RunScorecard) -> Class {
    classify_with(sheet, card, true)
}

fn classify_with(sheet: &WorksheetScore, card: &RunScorecard, tooltips: bool) -> Class {
    let outcomes = [sheet.g1, sheet.g4a_fixture, sheet.g4a_live, sheet.live_data];
    let built = sheet.planned
        && sheet.dax
        && sheet.layer.as_deref() != Some("placeholder")
        && sheet.omissions.is_empty()
        && held(sheet).is_none();
    if !built {
        return Class::Failing;
    }
    let tooltips_differ = tooltips
        && sheet
            .tooltips
            .as_ref()
            .is_some_and(|t| t.line.status.fails());
    let window_failure = tooltips
        && sheet.g1 == Some(GateOutcome::Pass)
        && sheet.fused_failure.is_none()
        && has_mark_window(sheet);
    // G3 and the module's conformance judge only the sheets whose module reads an input: they
    // can make a sheet fail, and their absence does not keep it from passing.
    let failing = outcomes.contains(&Some(GateOutcome::Fail))
        || [sheet.g3_fixture, sheet.g3_live, sheet.conformance].contains(&Some(GateOutcome::Fail))
        || tooltips_differ
        || window_failure;
    if failing {
        let mine = |c: &rfm_ir::gates::FailedCheck| {
            let subject = c.subject.as_str();
            subject == sheet.worksheet
                || sheet.query.as_deref() == Some(subject)
                || subject
                    .strip_suffix(sheet.worksheet.as_str())
                    .is_some_and(|rest| rest.ends_with('/'))
                || (((tooltips_differ && c.check == "tooltips")
                    || (window_failure && c.check == "markWindow"))
                    && c.gate == GateId::G4c
                    && sheet
                        .tooltips
                        .as_ref()
                        .is_some_and(|t| t.zones.iter().any(|z| z == subject)))
        };
        let checks: Vec<_> = card
            .failed_checks
            .iter()
            .filter(|c| mine(c) && !unserved_check(c))
            .collect();
        let open = checks.iter().any(|c| c.accepted.is_none());
        return if !checks.is_empty() && !open {
            Class::Accepted
        } else {
            Class::Failing
        };
    }
    if !outcomes.iter().all(|o| *o == Some(GateOutcome::Pass)) {
        Class::NotEvaluated
    } else if tooltips && tooltips_cause(sheet).is_some() {
        Class::PassingTooltipsUnjudged
    } else if sheet.unserved.is_empty() {
        Class::Passing
    } else {
        Class::PassingUnserved
    }
}

/// The label of a worksheet whose scorecard does not record tooltips, after its class as it was
/// then: what `--compare` keys, so that a move out of it reads as newly measured.
pub const TOOLTIPS_UNRECORDED: &str = "(tooltips unrecorded)";

/// A worksheet's class as the comparison keys it: `passingUnserved 2` counts the unserved states
/// (their causes are a key of their own, since an older scorecard does not record them). A
/// worksheet of a scorecard before version 5 that would pass but for its unrecorded tooltips is
/// keyed by that class and [`TOOLTIPS_UNRECORDED`]: `passing (tooltips unrecorded)`.
#[must_use]
pub fn class_label(sheet: &WorksheetScore, card: &RunScorecard) -> String {
    let mut class = classify(sheet, card);
    let unrecorded = class == Class::PassingTooltipsUnjudged && sheet.tooltips.is_none();
    if unrecorded {
        class = classify_with(sheet, card, false);
    }
    let mut label = if class == Class::PassingUnserved {
        format!("{} {}", class.as_str(), sheet.unserved.len())
    } else {
        class.as_str().to_owned()
    };
    if unrecorded {
        label.push(' ');
        label.push_str(TOOLTIPS_UNRECORDED);
    }
    label
}

/// A worksheet's class as the comparison keys it when the other side records no tooltips: its
/// class by everything but its tooltips, with no mark, so that two runs of which one predates
/// the tooltip line differ only where something both record differs.
#[must_use]
pub fn class_label_without_tooltips(sheet: &WorksheetScore, card: &RunScorecard) -> String {
    let class = classify_with(sheet, card, false);
    if class == Class::PassingUnserved {
        format!("{} {}", class.as_str(), sheet.unserved.len())
    } else {
        class.as_str().to_owned()
    }
}

/// A not-evaluated worksheet's cause: its first check not evaluated, G1 by the cause it names.
fn not_evaluated_cause(sheet: &WorksheetScore) -> String {
    let state = |o: Option<GateOutcome>| match o {
        Some(GateOutcome::NotEvaluable) => "notEvaluable",
        _ => "notRun",
    };
    if sheet.g1 != Some(GateOutcome::Pass) {
        return format!(
            "g1 {}",
            sheet.g1_cause.as_deref().unwrap_or(state(sheet.g1))
        );
    }
    for (name, outcome) in [
        ("g4a fixture", sheet.g4a_fixture),
        ("g4a live", sheet.g4a_live),
        ("live data", sheet.live_data),
    ] {
        if outcome != Some(GateOutcome::Pass) {
            return format!("{name} {}", state(outcome));
        }
    }
    "notEvaluated".to_owned()
}

fn worksheets(card: &RunScorecard) -> Worksheets {
    let mut w = Worksheets {
        visible: card.worksheets.len(),
        ..Worksheets::default()
    };
    for sheet in &card.worksheets {
        w.planned += usize::from(sheet.planned);
        w.with_query += usize::from(sheet.dax);
        match sheet.layer.as_deref() {
            Some("placeholder") => w.placeholders += 1,
            Some(_) => w.drawn += 1,
            None => {}
        }
        w.tooltips.count(sheet);
        match classify(sheet, card) {
            Class::Passing => w.passing += 1,
            Class::PassingUnserved => {
                w.passing_unserved += 1;
                w.unserved_states += sheet.unserved.len();
            }
            Class::PassingTooltipsUnjudged => w.passing_tooltips_unjudged += 1,
            Class::Accepted => w.accepted += 1,
            Class::Failing => w.failing += 1,
            Class::NotEvaluated => {
                w.not_evaluated += 1;
                *w.not_evaluated_causes
                    .entry(not_evaluated_cause(sheet))
                    .or_default() += 1;
            }
        }
    }
    w
}

fn add(total: &mut Worksheets, w: &Worksheets) {
    total.visible += w.visible;
    total.planned += w.planned;
    total.with_query += w.with_query;
    total.drawn += w.drawn;
    total.placeholders += w.placeholders;
    total.passing += w.passing;
    total.passing_unserved += w.passing_unserved;
    total.unserved_states += w.unserved_states;
    total.accepted += w.accepted;
    total.failing += w.failing;
    total.not_evaluated += w.not_evaluated;
    total.passing_tooltips_unjudged += w.passing_tooltips_unjudged;
    total.tooltips.add(&w.tooltips);
    for (cause, n) in &w.not_evaluated_causes {
        *total.not_evaluated_causes.entry(cause.clone()).or_default() += n;
    }
}

/// The row of one workbook, from its record and its scorecard (none when its run did not
/// finish).
pub fn row(job: &Job, record: &Record, card: Option<&RunScorecard>, scorecard: &str) -> Row {
    let mut row = Row {
        id: job.id.clone(),
        workbook: util::file_name(&job.workbook),
        view_url: job.view_url.clone(),
        control: job.control,
        workspace: job.workspace.as_ref().map(|w| w.name.clone()),
        result: RunResult::Failed,
        exit: record.exit,
        error: record.error.clone(),
        reused: record.reused,
        seconds: record.seconds,
        steps: BTreeMap::new(),
        throttled: Vec::new(),
        truth: None,
        captured_at: None,
        worksheets: Worksheets::default(),
        modules: None,
        placeholders: BTreeMap::new(),
        omissions: BTreeMap::new(),
        unserved: BTreeMap::new(),
        migrated: None,
        blockers: BTreeMap::new(),
        failed_checks: BTreeMap::new(),
        unserved_checks: 0,
        gates: BTreeMap::new(),
        not_evaluable: BTreeMap::new(),
        failures: Vec::new(),
        unevaluated: Vec::new(),
        items: None,
        scorecard: None,
    };
    let Some(card) = card.filter(|_| record.finished()) else {
        if row.error.is_none() {
            row.error = Some(match record.exit {
                Some(code) => format!("the run exited with {code} and left no scorecard"),
                None => "the run did not finish".to_owned(),
            });
        }
        return row;
    };
    // The exit code and the scorecard must agree; when they do not, the stricter wins. A
    // scorecard before version 5 that compared nothing with Tableau's rendered view is not fully
    // evaluated, whatever its run exited with ([`crate::score::result_of`]).
    row.result = match (crate::score::result_of(card), record.exit) {
        (RunResult::Passed, Some(0)) => RunResult::Passed,
        (RunResult::Passed | RunResult::PassedWithAcceptedDeviations, Some(ACCEPTED_EXIT)) => {
            RunResult::PassedWithAcceptedDeviations
        }
        (RunResult::PassedWithAcceptedDeviations, Some(0)) => {
            RunResult::PassedWithAcceptedDeviations
        }
        (
            RunResult::Passed
            | RunResult::PassedWithAcceptedDeviations
            | RunResult::PassedNotFullyEvaluated,
            Some(NOT_FULLY_EVALUATED_EXIT),
        )
        | (RunResult::PassedNotFullyEvaluated, Some(0 | ACCEPTED_EXIT)) => {
            RunResult::PassedNotFullyEvaluated
        }
        (RunResult::NotFullyCompared, Some(NOT_FULLY_EVALUATED_EXIT)) => {
            RunResult::NotFullyCompared
        }
        _ => RunResult::Failed,
    };
    row.unevaluated = crate::score::unevaluated_of(card);
    row.scorecard = Some(scorecard.to_owned());
    row.steps = card
        .steps
        .iter()
        .filter(|s| s.status != rfm_ir::gates::StepStatus::NotRun)
        .map(|s| (s.step.clone(), s.seconds))
        .collect();
    row.worksheets = worksheets(card);
    row.truth = Some(Truth::of(card));
    row.captured_at.clone_from(&card.captured_at);
    let statuses: Vec<_> = card.worksheets.iter().filter_map(|w| w.module).collect();
    if !statuses.is_empty() {
        row.modules = Some(Modules {
            complete: statuses
                .iter()
                .filter(|s| **s == rfm_ir::plan::ModuleStatus::Complete)
                .count(),
            partial: statuses
                .iter()
                .filter(|s| **s == rfm_ir::plan::ModuleStatus::Partial)
                .count(),
        });
    }
    row.placeholders.clone_from(&card.placeholders);
    row.omissions.clone_from(&card.omissions);
    row.items = ItemCounts::of(&card.items);
    row.migrated = Wholly::of(card);
    for sheet in &card.worksheets {
        for (cause, checks) in &sheet.unserved_causes {
            let entry = row.unserved.entry(cause.clone()).or_default();
            entry[0] += checks.len();
            entry[1] += 1;
        }
    }
    for sheet in &card.worksheets {
        let constructs: BTreeSet<String> = sheet
            .blockers
            .iter()
            .filter_map(|b| construct_of(b))
            .map(|(lane, c)| format!("{lane} {c}"))
            .collect();
        for c in constructs {
            *row.blockers.entry(c).or_default() += 1;
        }
    }
    for check in &card.failed_checks {
        let counts = row
            .failed_checks
            .entry(gate_name(check.gate, check.mode))
            .or_default();
        counts[0] += 1;
        counts[1] += usize::from(check.accepted.is_some());
        row.unserved_checks += usize::from(unserved_check(check));
    }
    for gate in &card.gates {
        let outcome = match gate.outcome {
            Some(GateOutcome::Pass) => "pass",
            Some(GateOutcome::Fail) => "fail",
            Some(GateOutcome::NotEvaluable) => "notEvaluable",
            None => "notRun",
        };
        let name = gate_name(gate.gate, gate.mode);
        if outcome == "notEvaluable"
            && let Some(c) = gate
                .coverage
                .as_ref()
                .filter(|c| !c.not_evaluable.is_empty())
        {
            row.not_evaluable
                .insert(name.clone(), c.not_evaluable.keys().cloned().collect());
        }
        row.gates.insert(name, outcome.to_owned());
    }
    row.failures.clone_from(&card.failures);
    row
}

/// The portfolio over the rows.
pub fn summarize(tool: ToolIdentity, manifest: &str, rows: Vec<Row>) -> Portfolio {
    let mut results = Results::default();
    let mut total = Worksheets::default();
    let mut blockers: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    let mut placeholders: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    let mut checks: BTreeMap<String, (usize, usize, usize, usize)> = BTreeMap::new();
    let mut seconds = 0.0;
    let mut modules: Option<Modules> = None;
    let mut items: Option<ItemCounts> = None;
    let mut gates: BTreeMap<String, GateWorkbooks> = BTreeMap::new();
    let mut truth = Truth::default();
    let mut controls: Option<Truth> = None;
    let mut migrated: Option<Migrated> = None;
    let mut unserved: BTreeMap<String, (usize, usize, usize)> = BTreeMap::new();
    let mut omissions: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    for row in &rows {
        if row.control {
            let c = controls.get_or_insert_with(Truth::default);
            if let Some(t) = &row.truth {
                c.add(t);
            }
        } else if let Some(t) = &row.truth {
            truth.add(t);
        }
        if let Some(w) = row.migrated.as_ref().filter(|_| !row.control) {
            let m = migrated.get_or_insert_with(Migrated::default);
            m.workbooks += 1;
            m.wholly += usize::from(w.wholly);
            m.plan_wholly += usize::from(w.plan_wholly);
            m.proven += usize::from(w.proven);
            for cause in w.causes.keys() {
                *m.causes.entry(cause.clone()).or_default() += 1;
            }
            if let [(cause, _)] = w.causes.iter().collect::<Vec<_>>().as_slice() {
                *m.sole_causes.entry((*cause).clone()).or_default() += 1;
            }
        }
        for (cause, [states, sheets]) in &row.unserved {
            let entry = unserved.entry(cause.clone()).or_default();
            entry.0 += states;
            entry.1 += sheets;
            entry.2 += 1;
        }
        for (construct, n) in &row.omissions {
            let entry = omissions.entry(construct.clone()).or_default();
            entry.0 += n;
            entry.1 += 1;
        }
        for (gate, outcome) in &row.gates {
            let g = gates.entry(gate.clone()).or_insert_with(|| GateWorkbooks {
                gate: gate.clone(),
                ..GateWorkbooks::default()
            });
            match outcome.as_str() {
                "pass" => g.passed += 1,
                "fail" => g.failed += 1,
                "notEvaluable" => g.not_evaluable += 1,
                _ => g.not_run += 1,
            }
            for reason in row.not_evaluable.get(gate).into_iter().flatten() {
                *g.reasons.entry(reason.clone()).or_default() += 1;
            }
        }
        if let Some(i) = &row.items {
            items.get_or_insert_with(ItemCounts::default).add(i);
        }
        if let Some(m) = &row.modules {
            let total = modules.get_or_insert_with(Modules::default);
            total.complete += m.complete;
            total.partial += m.partial;
        }
        match row.result {
            _ if row.scorecard.is_none() => results.did_not_finish += 1,
            RunResult::Passed => results.passed += 1,
            RunResult::PassedWithAcceptedDeviations => {
                results.passed_with_accepted_deviations += 1;
            }
            RunResult::PassedNotFullyEvaluated => results.passed_not_fully_evaluated += 1,
            RunResult::NotFullyCompared | RunResult::Failed => results.failed += 1,
        }
        add(&mut total, &row.worksheets);
        for (construct, n) in &row.blockers {
            let entry = blockers.entry(construct.clone()).or_default();
            entry.0 += n;
            entry.1 += 1;
        }
        for (construct, n) in &row.placeholders {
            let entry = placeholders.entry(construct.clone()).or_default();
            entry.0 += n;
            entry.1 += 1;
        }
        for (gate, [failed, accepted]) in &row.failed_checks {
            let entry = checks.entry(gate.clone()).or_default();
            entry.0 += failed;
            entry.1 += accepted;
            entry.2 += 1;
        }
        if row.unserved_checks > 0 {
            checks
                .entry(gate_name(GateId::Modules, None))
                .or_default()
                .3 += row.unserved_checks;
        }
        if !row.reused {
            seconds += row.seconds;
        }
    }
    let ranked = |counts: BTreeMap<String, (usize, usize)>, lane: Option<&str>| {
        let mut out: Vec<ConstructCount> = counts
            .into_iter()
            .map(|(key, (count, workbooks))| {
                let (lane, construct) = match lane {
                    Some(lane) => (lane.to_owned(), key),
                    None => match key.split_once(' ') {
                        Some((lane, construct)) => (lane.to_owned(), construct.to_owned()),
                        None => (String::new(), key),
                    },
                };
                ConstructCount {
                    lane,
                    construct,
                    count,
                    workbooks,
                }
            })
            .collect();
        out.sort_by(|a, b| {
            b.count
                .cmp(&a.count)
                .then(b.workbooks.cmp(&a.workbooks))
                .then_with(|| a.lane.cmp(&b.lane))
                .then_with(|| a.construct.cmp(&b.construct))
        });
        out
    };
    let mut failed_checks: Vec<GateChecks> = checks
        .into_iter()
        .map(
            |(gate, (checks, accepted, workbooks, unserved))| GateChecks {
                gate,
                checks,
                accepted,
                workbooks,
                unserved,
            },
        )
        .collect();
    failed_checks.sort_by(|a, b| b.checks.cmp(&a.checks).then_with(|| a.gate.cmp(&b.gate)));
    let mut unserved: Vec<UnservedCount> = unserved
        .into_iter()
        .map(|(cause, (states, worksheets, workbooks))| UnservedCount {
            cause,
            states,
            worksheets,
            workbooks,
        })
        .collect();
    unserved.sort_by(|a, b| {
        b.states
            .cmp(&a.states)
            .then(b.worksheets.cmp(&a.worksheets))
            .then_with(|| a.cause.cmp(&b.cause))
    });
    Portfolio {
        version: PORTFOLIO_VERSION,
        tool,
        manifest: manifest.to_owned(),
        truth,
        controls,
        tokens: 0,
        results,
        worksheets: total,
        migrated,
        unserved,
        omissions: ranked(omissions, Some("drawing")),
        blockers: ranked(blockers, None),
        placeholders: ranked(placeholders, Some("drawing")),
        failed_checks,
        gates: gates.into_values().collect(),
        modules,
        items,
        seconds,
        rows,
        wall_seconds: None,
        captures: None,
        comparison: None,
    }
}

/// Builds the portfolio of a batch from its records and the scorecards in `out`.
pub fn build(
    tool: ToolIdentity,
    manifest: &str,
    out: &Path,
    jobs: &[Job],
    records: &[Record],
) -> Portfolio {
    let rows = jobs
        .iter()
        .filter_map(|job| {
            let record = records.iter().find(|r| r.id == job.id)?;
            let dir = batch::run_dir(out, &job.id);
            let path = dir.join("scorecard.json");
            // A run cut off in its directory left the earlier run's scorecard beside reports it
            // may have half rewritten: nothing there is this workbook's result.
            let cut_off = crate::unfinished(&dir);
            let card: Option<RunScorecard> = cut_off
                .is_none()
                .then(|| util::read_json(&path).ok())
                .flatten();
            let relative = util::relative(out, &path);
            let mut row = row(job, record, card.as_ref(), &relative);
            if let Some(why) = cut_off {
                row.error = Some(why);
            } else if record.finished()
                && card.is_none()
                && record.error.is_none()
                && path.is_file()
            {
                row.error = Some(format!("{relative} cannot be read"));
            }
            if let Some(data) = card
                .as_ref()
                .and_then(|c| c.artifacts.get("data.scorecard"))
                .and_then(|p| path.parent().map(|dir| dir.join(p)))
                .and_then(|p| util::read_json::<serde_json::Value>(&p).ok())
            {
                data_steps(&mut row, &data);
            }
            row.throttled
                .extend(throttled_logs(&out.join("logs"), &job.id));
            Some(row)
        })
        .collect();
    summarize(tool, manifest, rows)
}

/// The data path's steps and throttling, from its scorecard (`data/scorecard.json`), read loosely:
/// a field it lacks adds nothing.
fn data_steps(row: &mut Row, data: &serde_json::Value) {
    if let Some(steps) = data.get("steps").and_then(serde_json::Value::as_object) {
        for (step, s) in steps {
            let ran = s.get("status").and_then(serde_json::Value::as_str) != Some("notRun");
            if let Some(seconds) = s.get("seconds").and_then(serde_json::Value::as_f64)
                && ran
            {
                row.steps.insert(format!("data {step}"), seconds);
            }
        }
    }
    let t = data.get("throttling");
    let n = |key: &str| {
        t.and_then(|t| t.get(key))
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0)
    };
    let (queries, runs, retry) = (n("throttledQueries"), n("throttledRuns"), n("retryMs"));
    if queries + runs > 0 {
        row.throttled.push(format!(
            "data: {queries} queries and {runs} Spark runs throttled, {:.1} s of retries",
            retry as f64 / 1000.0
        ));
    }
}

/// The logs of one workbook's run and captures (`logs/<id>.log`, `logs/<id>.<kind>.log`, and
/// `.partial.log`) that name throttling: each one's name and its first such line.
fn throttled_logs(logs: &Path, id: &str) -> Vec<String> {
    let names = std::iter::once(format!("{id}.log")).chain(
        ["capture", "evidence"]
            .into_iter()
            .flat_map(|k| [format!("{id}.{k}.log"), format!("{id}.{k}.partial.log")]),
    );
    names
        .filter_map(|name| {
            let text = std::fs::read_to_string(logs.join(&name)).ok()?;
            let line = text.lines().find(|l| names_throttling(l))?;
            let line: String = line.trim().chars().take(160).collect();
            Some(format!("{name}: {line}"))
        })
        .collect()
}

/// Whether a log line names throttling: `429` as a number of its own (not inside an id),
/// `Too Many Requests`, or `throttl…` other than a count of none.
fn names_throttling(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let status = lower.match_indices("429").any(|(i, _)| {
        let before = i.checked_sub(1).map(|j| bytes[j]);
        let after = bytes.get(i + 3).copied();
        !before.is_some_and(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
            && !after.is_some_and(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    });
    status
        || lower.contains("too many requests")
        || (lower.contains("throttl")
            && !["0 throttled", "throttled 0", "throttled: 0"]
                .iter()
                .any(|none| lower.contains(none)))
}

/// The batch's result: failed when any workbook failed or did not finish (a batch with a run
/// unfinished is not a pass, though that run is not counted as failing), passed but not fully
/// evaluated when any was, passed with accepted deviations when any did, passed otherwise.
pub fn result(portfolio: &Portfolio) -> RunResult {
    if portfolio.results.failed > 0 || portfolio.results.did_not_finish > 0 {
        RunResult::Failed
    } else if portfolio.results.passed_not_fully_evaluated > 0 {
        RunResult::PassedNotFullyEvaluated
    } else if portfolio.results.passed_with_accepted_deviations > 0 {
        RunResult::PassedWithAcceptedDeviations
    } else {
        RunResult::Passed
    }
}

pub(crate) const PAGE_STYLE: &str = "td.r{white-space:nowrap}.small{font-size:.85em}\
.filters{margin:.25rem 0}.filters label{margin-right:.75rem}label[for]{cursor:pointer}\
input[type=radio]{margin:0 .2rem 0 0;vertical-align:middle}";

/// Constructs shown in each table of the page; the rest are in the JSON.
pub(crate) const ON_PAGE: usize = 25;

/// The work plan's constructs the workbooks table can be filtered by.
const FILTERS: usize = 20;

/// The results the workbooks table can be filtered by: the radio's id, a row's class, the label.
const RESULT_FILTERS: [(&str, &str); 5] = [
    ("failed", "failed"),
    ("unfinished", "did not finish"),
    ("nfe", "passed, not fully evaluated"),
    ("acc", "passed with accepted deviations"),
    ("passed", "passed"),
];

/// The page's style: the shared style and, for the filters, one rule per filter that hides the
/// rows without its class when its radio is checked (no script: the page's policy allows none).
fn page_style() -> String {
    let mut style = format!("{STYLE}{PAGE_STYLE}");
    for (id, _) in RESULT_FILTERS {
        let _ = write!(
            style,
            "#r-{id}:checked~table.rows tbody tr:not(.{id}){{display:none}}"
        );
    }
    for i in 0..FILTERS {
        let _ = write!(
            style,
            "#b-{i}:checked~table.rows tbody tr:not(.b{i}){{display:none}}"
        );
    }
    style
}

/// The portfolio page.
pub fn render(p: &Portfolio) -> String {
    let style = page_style();
    let title = format!("Migration portfolio: {}", p.manifest);
    let mut h = head(&title, &style);
    let r = &p.results;
    let workbooks = r.passed
        + r.passed_with_accepted_deviations
        + r.passed_not_fully_evaluated
        + r.failed
        + r.did_not_finish;
    let _ = writeln!(
        h,
        "<p>{workbooks} workbooks: <span class=\"o pass\">{} passed</span> \
         <span class=\"o acc\">{} passed with accepted deviations</span> \
         <span class=\"o acc\">{} passed, not fully evaluated</span> \
         <span class=\"o fail\">{} failed</span> \
         <span class=\"o nr\">{} did not finish</span> (not judged). \
         Tool {} at <code>{}</code>; language-model tokens {}; runs' time {:.0} s, summed over \
         the workbooks started.</p>",
        r.passed,
        r.passed_with_accepted_deviations,
        r.passed_not_fully_evaluated,
        r.failed,
        r.did_not_finish,
        esc(&p.tool.version),
        esc(&p.tool.commit),
        p.tokens,
        p.seconds
    );
    let mut wanting: BTreeMap<(bool, &str, &str), usize> = BTreeMap::new();
    for row in &p.rows {
        let seen: BTreeSet<_> = row
            .unevaluated
            .iter()
            .map(|u| {
                (
                    crate::score::missing_input(&u.cause),
                    u.gate.label(),
                    u.supply.as_str(),
                )
            })
            .collect();
        for key in seen {
            *wanting.entry(key).or_default() += 1;
        }
    }
    if !wanting.is_empty() {
        let why = if wanting.keys().all(|(input, _, _)| *input) {
            " for want of an input"
        } else {
            ""
        };
        let _ = writeln!(h, "<p>Not fully evaluated{why}:</p><ul>");
        for ((input, gate, supply), n) in wanting {
            let action = if input { "supply " } else { "" };
            let _ = writeln!(
                h,
                "<li>{n} workbooks without {gate}: {action}{}</li>",
                esc(supply)
            );
        }
        let _ = writeln!(h, "</ul>");
    }
    if let Some(wall) = p.wall_seconds {
        let _ = writeln!(
            h,
            "<p>The batch took {wall:.0} s from start to this page, captures included.</p>"
        );
    }
    if let Some(c) = &p.captures {
        let lines = c.lines();
        let _ = writeln!(
            h,
            "<p>{}</p>",
            esc(lines.first().map_or("", String::as_str))
        );
        if lines.len() > 1 {
            let _ = writeln!(h, "<ul class=\"small\">");
            for line in &lines[1..] {
                let _ = writeln!(h, "<li>{}</li>", esc(line));
            }
            let _ = writeln!(h, "</ul>");
        }
    }
    if let Some(i) = &p.items {
        let kinds: Vec<String> = i
            .left_by_type
            .iter()
            .map(|(kind, n)| format!("{n} {kind}"))
            .collect();
        let _ = writeln!(
            h,
            "<p>Workspace items: {} created, {} deleted again (job notebooks), {} left ({}); a \
             workspace holds at most 1,000.</p>",
            i.created,
            i.deleted,
            i.left,
            esc(&kinds.join(", "))
        );
    }
    truth(&mut h, p);
    if let Some(m) = &p.migrated {
        let _ = writeln!(
            h,
            "<h2>Wholly migrated</h2>\n<p class=\"muted\">A workbook is wholly migrated when its \
             app is complete (no placeholder, no omission) and shows every worksheet a viewer \
             of the published workbook can reach (on a dashboard, in a tooltip, as a tab of its \
             own) planned with a generated query. The second line counts the worksheets of the \
             data plan instead; the third adds that every app worksheet passes G1. {} of {} \
             workbooks' runs say{}.</p>\n<ul>",
            m.workbooks,
            p.portfolio_rows(),
            if p.controls.is_some() {
                " (controls apart)"
            } else {
                ""
            }
        );
        for line in m.lines(p.portfolio_rows()) {
            let _ = writeln!(h, "<li>{}</li>", esc(line.trim()));
        }
        let _ = writeln!(h, "</ul>");
    }
    if let Some(c) = &p.comparison {
        comparison(&mut h, c);
    }
    let w = &p.worksheets;
    let _ = writeln!(
        h,
        "<h2>Worksheets</h2>\n<p>{}.</p>\n<p class=\"muted\">Passing with states unserved by \
         name: right in every state its query module serves (the saved state among them), the \
         module partial, refusing the rest by name; each unserved state is a failed check of the \
         modules gate, so the run does not pass until the module serves it or a person accepts \
         it.</p>\n<dl>",
        esc(&w.line())
    );
    for (k, v) in [
        ("Visible", w.visible),
        ("Planned", w.planned),
        ("With a generated query", w.with_query),
        ("Drawn", w.drawn),
        ("Placeholders", w.placeholders),
        ("Passing", w.passing),
        ("Passing with states unserved by name", w.passing_unserved),
        ("Of them, states unserved", w.unserved_states),
        (
            "Passing, tooltips not evaluated",
            w.passing_tooltips_unjudged,
        ),
        ("Failing, accepted", w.accepted),
        ("Failing", w.failing),
        ("Not fully evaluated", w.not_evaluated),
    ] {
        let _ = writeln!(h, "<dt>{k}</dt><dd>{v}</dd>");
    }
    let _ = writeln!(h, "</dl>");
    let t = &w.tooltips;
    if t.agreeing + t.switched_off + t.differing + t.not_evaluated > 0 {
        let _ = writeln!(
            h,
            "<p>{}.</p>\n<p class=\"muted\">Tooltips: a worksheet passes only when its tooltips \
             were compared and agree, or the workbook switches them off and the app shows none; \
             a worksheet right in everything else whose tooltips were not compared is passing, \
             tooltips not evaluated, and never counted as passing.</p>",
            esc(&t.line())
        );
    }
    if !t.causes.is_empty() {
        let mut causes: Vec<(&String, &usize)> = t.causes.iter().collect();
        causes.sort_by(|a, b| b.1.cmp(a.1).then_with(|| a.0.cmp(b.0)));
        let causes: Vec<String> = causes
            .iter()
            .map(|(c, n)| format!("<code>{}</code> {n}", esc(c)))
            .collect();
        let _ = writeln!(
            h,
            "<p>Tooltips not evaluated, by cause: {}.</p>",
            causes.join(", ")
        );
    }
    if !w.not_evaluated_causes.is_empty() {
        let mut causes: Vec<(&String, &usize)> = w.not_evaluated_causes.iter().collect();
        causes.sort_by(|a, b| b.1.cmp(a.1).then_with(|| a.0.cmp(b.0)));
        let causes: Vec<String> = causes
            .iter()
            .map(|(c, n)| format!("<code>{}</code> {n}", esc(c)))
            .collect();
        let _ = writeln!(h, "<p>Not evaluated, by cause: {}.</p>", causes.join(", "));
    }
    if !p.unserved.is_empty() {
        let _ = writeln!(
            h,
            "<table><thead><tr><th>Unserved, by the construct serving it needs</th>\
             <th>States</th><th>Worksheets</th><th>Workbooks</th></tr></thead><tbody>"
        );
        for u in p.unserved.iter().take(ON_PAGE) {
            let _ = writeln!(
                h,
                "<tr><td><code>{}</code></td><td class=\"n\">{}</td><td class=\"n\">{}</td>\
                 <td class=\"n\">{}</td></tr>",
                esc(&u.cause),
                u.states,
                u.worksheets,
                u.workbooks
            );
        }
        let _ = writeln!(h, "</tbody></table>");
    }
    match &p.modules {
        Some(m) => {
            let _ = writeln!(
                h,
                "<p>Query modules: {} complete, {} partial.</p>",
                m.complete, m.partial
            );
        }
        None => {
            let _ = writeln!(
                h,
                "<p class=\"muted\">Query modules complete and partial: not yet reported by the run.</p>"
            );
        }
    }
    constructs(
        &mut h,
        "Work plan: what blocks the most worksheets",
        "Worksheets",
        &p.blockers,
        "Nothing blocks a worksheet.",
        true,
    );
    constructs(
        &mut h,
        "Placeholders by construct",
        "Placeholders",
        &p.placeholders,
        "No placeholder.",
        false,
    );
    constructs(
        &mut h,
        "Omissions by construct (counted with the placeholders)",
        "Sheets or dashboard conditions",
        &p.omissions,
        "No omission.",
        false,
    );
    let _ = writeln!(h, "<h2>Failed checks by gate</h2>");
    if p.failed_checks.is_empty() {
        let _ = writeln!(h, "<p>No failed check.</p>");
    } else {
        let _ = writeln!(
            h,
            "<table><thead><tr><th>Gate</th><th>Failed checks</th><th>Accepted</th>\
             <th>Workbooks</th></tr></thead><tbody>"
        );
        for g in &p.failed_checks {
            let unserved = if g.unserved > 0 {
                format!(" ({} unserved states)", g.unserved)
            } else {
                String::new()
            };
            let _ = writeln!(
                h,
                "<tr><td>{}</td><td class=\"n\">{}{unserved}</td><td class=\"n\">{}</td><td class=\"n\">{}</td></tr>",
                esc(&g.gate),
                g.checks,
                g.accepted,
                g.workbooks
            );
        }
        let _ = writeln!(h, "</tbody></table>");
        let _ = writeln!(
            h,
            "<p class=\"muted\">A failed check is one subject and one kind of failure, as the \
             scorecard lists it. The layout gate counts a zone's issues of one kind once, and a \
             dashboard's console errors once, so its count is not the number of zone issues. \
             The modules gate counts each unserved state \
             of a partial module as a failed check; its report (<code>modules.json</code>) judges \
             only the states the modules serve.</p>"
        );
    }
    gates(&mut h, &p.gates);
    rows(&mut h, &p.rows, &p.blockers);
    h.push_str("</body>\n</html>\n");
    h
}

/// The truth table, first: the totals and the causes; each workbook's is in its row.
fn truth(h: &mut String, p: &Portfolio) {
    let t = &p.truth;
    let _ = writeln!(
        h,
        "<h2>Truth table</h2>\n<p class=\"muted\">Of the worksheets the tool calls ready (drawn \
         on the app's dashboards, and planned with a generated query or blocked only by what \
         staging finds), how many G1 proves right and wrong.</p>\n<table><thead><tr>\
         <th>Ready</th><th>G1 pass</th><th>G1 fail</th><th>Refused by Fabric</th>\
         <th>Not judged</th><th>Tooltips not judged</th><th>Blocked at run</th>\
         <th>Not ready: blocked at plan</th></tr>\
         </thead><tbody><tr>\
         <td class=\"n\">{}</td><td class=\"n\">{}</td><td class=\"n\">{}</td>\
         <td class=\"n\">{}</td><td class=\"n\">{}</td><td class=\"n\">{}</td>\
         <td class=\"n\">{}</td><td class=\"n\">{}</td></tr></tbody></table>\n\
         <p class=\"muted\">A pass is right by G1 and its tooltips compared and agreeing (or \
         switched off on both sides); right by G1 with tooltips not evaluated is tooltips not \
         judged, and tooltips that differ are a fail.</p>",
        t.ready,
        t.pass,
        t.fail,
        t.refused,
        t.not_judged,
        t.tooltips_not_judged,
        t.blocked_at_run,
        t.blocked_at_plan
    );
    if !t.strength.is_empty() {
        let _ = writeln!(
            h,
            "<p>Right, {}.</p>\n<p class=\"muted\">The strength says how much a G1 pass shows: \
             varying (a numeric measure takes more than one value), constant (every numeric \
             measure takes one value, which a wrong calculation can equal), a single row, or \
             keys only (no numeric measure compared). A pass of any strength is a pass.</p>",
            esc(t.strength.line().trim_start_matches("right "))
        );
    }
    if !t.domains.is_empty() {
        let _ = writeln!(
            h,
            "<p>{}.</p>\n<p class=\"muted\">The domain gate counts filter controls, not \
             worksheets: each control's listed values against what Tableau's control shows on \
             its page (rule a), else against the domain Tableau's API returns (rule c); a \
             slider over relevant values that no page shows is not evaluable (rule b). A failing \
             control fails its workbook and changes no G1 count above.</p>",
            esc(&t
                .domains
                .line()
                .replacen("filter controls", "Filter controls", 1))
        );
    }
    if let Some(c) = &p.controls {
        let _ = writeln!(
            h,
            "<p>Controls ({} workbooks the manifest marks, counted apart): {}.</p>",
            p.rows.len() - p.portfolio_rows(),
            esc(&c.line())
        );
    }
    let _ = writeln!(
        h,
        "<p>Not ready, judged by G1 anyway: {} pass, {} fail.</p>\n<p class=\"muted\">The truth \
         table judges the saved state: a worksheet whose query module is partial and whose saved \
         state passes G1 is a pass here, and is passing with states unserved by name among the \
         worksheets below.</p>",
        t.others_pass, t.others_fail
    );
    if !t.causes.is_empty() {
        let mut causes: Vec<(&String, &usize)> = t.causes.iter().collect();
        causes.sort_by(|a, b| b.1.cmp(a.1).then_with(|| a.0.cmp(b.0)));
        let _ = writeln!(
            h,
            "<table><thead><tr><th>Ready and not right, or blocked at plan, by cause</th>\
             <th>Worksheets</th><th>Workbooks</th></tr></thead><tbody>"
        );
        for (cause, n) in causes.into_iter().take(ON_PAGE) {
            let workbooks = p
                .rows
                .iter()
                .filter(|r| {
                    r.truth
                        .as_ref()
                        .is_some_and(|t| t.causes.contains_key(cause))
                })
                .count();
            let _ = writeln!(
                h,
                "<tr><td>{}</td><td class=\"n\">{n}</td><td class=\"n\">{workbooks}</td></tr>",
                esc(cause)
            );
        }
        let _ = writeln!(h, "</tbody></table>");
    }
}

/// The start of a page without script, through its `<h1>`: the policy allows only the given
/// style, by its hash.
pub(crate) fn head(title: &str, style: &str) -> String {
    let mut h = String::new();
    let _ = write!(
        h,
        "<!doctype html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n\
         <meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; style-src '{}'; base-uri 'none'; form-action 'none'\">\n\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\
         <meta name=\"referrer\" content=\"no-referrer\">\n<title>{}</title>\n<style>{style}</style>\n</head>\n<body>\n",
        style_hash(style),
        esc(title)
    );
    let _ = writeln!(h, "<h1>{}</h1>", esc(title));
    h
}

/// The differences from an earlier batch, first among the details: two runs of the same inputs
/// that disagree are a defect until shown otherwise.
fn comparison(h: &mut String, c: &crate::compare::Comparison) {
    let _ = writeln!(h, "<h2>Compared with an earlier batch</h2>");
    let tool = c.tool.as_ref().map_or_else(String::new, |[a, b]| {
        format!(
            " The tool changed: <code>{}</code> then <code>{}</code>.",
            esc(a),
            esc(b)
        )
    });
    let _ = writeln!(
        h,
        "<p>{} of {} workbooks differ from <code>{}</code> ({} differences).{tool}</p>",
        c.differing,
        c.compared,
        esc(&c.earlier),
        c.differences
    );
    if !c.class_moves.is_empty() {
        let moves: Vec<String> = c
            .class_moves
            .iter()
            .map(|(m, n)| format!("{} {n}", esc(m)))
            .collect();
        let _ = writeln!(
            h,
            "<p>Worksheets that moved between classes: {}.</p>",
            moves.join(", ")
        );
    }
    if c.workbooks.is_empty() {
        return;
    }
    let _ = writeln!(
        h,
        "<table><thead><tr><th>Workbook</th><th>Inputs</th><th>What</th><th>Earlier</th>\
         <th>Now</th></tr></thead><tbody>"
    );
    for w in &c.workbooks {
        let inputs = match w.same_inputs {
            Some(true) => "same".to_owned(),
            _ => crate::compare::inputs_text(w),
        };
        for d in &w.differences {
            let _ = writeln!(
                h,
                "<tr><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td></tr>",
                esc(&w.id),
                esc(&inputs),
                esc(&d.what),
                esc(d.earlier.as_deref().unwrap_or("-")),
                esc(d.now.as_deref().unwrap_or("-"))
            );
        }
    }
    let _ = writeln!(h, "</tbody></table>");
}

/// Each gate over the workbooks: a gate that judged few of them is weak evidence, whatever it
/// found.
fn gates(h: &mut String, gates: &[GateWorkbooks]) {
    if gates.is_empty() {
        return;
    }
    let _ = writeln!(
        h,
        "<h2>Gates over the workbooks</h2>\n<table><thead><tr><th>Gate</th><th>Passed</th>\
         <th>Failed</th><th>Not evaluable</th><th>Not run</th><th>Why not evaluable</th></tr>\
         </thead><tbody>"
    );
    for g in gates {
        let reasons = g
            .reasons
            .iter()
            .map(|(r, n)| format!("{} {n}", esc(r)))
            .collect::<Vec<_>>()
            .join(", ");
        let _ = writeln!(
            h,
            "<tr><td>{}</td><td class=\"n\">{}</td><td class=\"n\">{}</td><td class=\"n\">{}</td>\
             <td class=\"n\">{}</td><td>{reasons}</td></tr>",
            esc(&g.gate),
            g.passed,
            g.failed,
            g.not_evaluable,
            g.not_run
        );
    }
    let _ = writeln!(h, "</tbody></table>");
}

/// A table of constructs, the first [`ON_PAGE`]; in the work plan (`filters`), the first
/// [`FILTERS`] are labels that filter the workbooks table by the construct.
pub(crate) fn constructs(
    h: &mut String,
    title: &str,
    what: &str,
    counts: &[ConstructCount],
    none: &str,
    filters: bool,
) {
    let _ = writeln!(h, "<h2>{}</h2>", esc(title));
    if counts.is_empty() {
        let _ = writeln!(h, "<p>{}</p>", esc(none));
        return;
    }
    if filters {
        let _ = writeln!(
            h,
            "<p class=\"muted\">A construct's name shows the workbooks it blocks, below.</p>"
        );
    }
    let _ = writeln!(
        h,
        "<table><thead><tr><th>Construct</th><th>Lane</th><th>{}</th><th>Workbooks</th>\
         </tr></thead><tbody>",
        esc(what)
    );
    for (i, c) in counts.iter().take(ON_PAGE).enumerate() {
        let name = if filters && i < FILTERS {
            format!(
                "<label for=\"b-{i}\"><code>{}</code></label>",
                esc(&c.construct)
            )
        } else {
            format!("<code>{}</code>", esc(&c.construct))
        };
        let _ = writeln!(
            h,
            "<tr><td>{name}</td><td>{}</td><td class=\"n\">{}</td><td class=\"n\">{}</td></tr>",
            esc(&c.lane),
            c.count,
            c.workbooks
        );
    }
    let _ = writeln!(h, "</tbody></table>");
    if counts.len() > ON_PAGE {
        let rest = &counts[ON_PAGE..];
        let _ = writeln!(
            h,
            "<p class=\"muted\">{} more constructs ({} {}) are in <code>portfolio.json</code>.</p>",
            rest.len(),
            rest.iter().map(|c| c.count).sum::<usize>(),
            esc(&what.to_lowercase())
        );
    }
}

fn rows(h: &mut String, rows: &[Row], blockers: &[ConstructCount]) {
    let filtered: Vec<String> = blockers
        .iter()
        .take(FILTERS)
        .map(|c| format!("{} {}", c.lane, c.construct))
        .collect();
    let count = |class: &str| {
        rows.iter()
            .filter(|r| row_classes(r, &filtered).split(' ').any(|c| c == class))
            .count()
    };
    let _ = writeln!(
        h,
        "<h2>Workbooks</h2>\n<p class=\"muted\">Failed first, then passed with accepted \
         deviations, then passed. Show only:</p>"
    );
    let _ = write!(
        h,
        "<input type=\"radio\" name=\"r\" id=\"r-all\" checked>\
         <label for=\"r-all\">all {}</label>",
        rows.len()
    );
    for (id, label) in RESULT_FILTERS {
        let _ = write!(
            h,
            "<input type=\"radio\" name=\"r\" id=\"r-{id}\"><label for=\"r-{id}\">{label} {}</label>",
            count(id)
        );
    }
    let _ = write!(
        h,
        "<br>\n<input type=\"radio\" name=\"b\" id=\"b-all\" checked><label for=\"b-all\">any \
         blocker</label>"
    );
    for (i, c) in blockers.iter().take(FILTERS).enumerate() {
        let _ = write!(
            h,
            "<input type=\"radio\" name=\"b\" id=\"b-{i}\"><label for=\"b-{i}\" class=\"small\">\
             {} {} ({})</label>",
            esc(&c.lane),
            esc(&c.construct),
            c.workbooks
        );
    }
    let _ = writeln!(
        h,
        "\n<table class=\"rows\"><thead><tr><th>Workbook</th><th>Result</th>\
         <th>Truth</th><th>Worksheets passing</th><th>Planned</th><th>Wholly migrated</th>\
         <th>Placeholders</th><th>Blockers</th>\
         <th>Failed checks</th><th>Time</th></tr></thead><tbody>"
    );
    let order = |r: &Row| match r.result {
        RunResult::NotFullyCompared | RunResult::Failed => 0,
        RunResult::PassedNotFullyEvaluated => 1,
        RunResult::PassedWithAcceptedDeviations => 2,
        RunResult::Passed => 3,
    };
    let mut sorted: Vec<&Row> = rows.iter().collect();
    sorted.sort_by(|a, b| order(a).cmp(&order(b)).then_with(|| a.id.cmp(&b.id)));
    for r in sorted {
        let badge = match r.result {
            _ if r.scorecard.is_none() => "<span class=\"o nr\">did not finish</span>",
            RunResult::Passed => "<span class=\"o pass\">passed</span>",
            RunResult::PassedWithAcceptedDeviations => "<span class=\"o acc\">accepted</span>",
            RunResult::PassedNotFullyEvaluated => {
                "<span class=\"o acc\">not fully evaluated</span>"
            }
            RunResult::NotFullyCompared => "<span class=\"o nfe\">not fully compared</span>",
            RunResult::Failed => "<span class=\"o fail\">failed</span>",
        };
        let joined = |map: &BTreeMap<String, usize>| {
            map.iter()
                .map(|(k, v)| format!("{k} {v}"))
                .collect::<Vec<_>>()
                .join(", ")
        };
        let checks = r
            .failed_checks
            .iter()
            .map(|(g, [f, a])| {
                if *a > 0 {
                    format!("{g} {f} ({a} accepted)")
                } else {
                    format!("{g} {f}")
                }
            })
            .collect::<Vec<_>>()
            .join(", ");
        let w = &r.worksheets;
        let mut passing = format!("{} / {}", w.passing, w.visible);
        if w.passing_unserved > 0 {
            let _ = write!(
                passing,
                "<br><span class=\"small\">+{} with {} states unserved</span>",
                w.passing_unserved, w.unserved_states
            );
        }
        if w.passing_tooltips_unjudged > 0 {
            let _ = write!(
                passing,
                "<br><span class=\"small\">+{} with tooltips not evaluated</span>",
                w.passing_tooltips_unjudged
            );
        }
        let wholly = r.migrated.as_ref().map_or_else(String::new, |m| {
            if m.proven {
                "yes, proven".to_owned()
            } else if m.wholly {
                "yes".to_owned()
            } else {
                match m.sole_cause() {
                    Some(cause) => format!("no, only {}", esc(&cause)),
                    None => format!("no ({} causes)", m.causes.len()),
                }
            }
        });
        let mut placeholders = r.placeholders.clone();
        for (c, n) in &r.omissions {
            *placeholders.entry(format!("{c} (omitted)")).or_default() += n;
        }
        let time = if r.reused {
            format!("{:.0} s, reused", r.seconds)
        } else {
            format!("{:.0} s", r.seconds)
        };
        let _ = writeln!(
            h,
            "<tr class=\"{}\"><td><b>{}</b><br><span class=\"small muted\">{}</span>{}{}</td><td>{badge}</td>\
             <td class=\"small\">{}</td><td class=\"n\">{passing}</td><td class=\"n\">{}</td>\
             <td class=\"small\">{wholly}</td><td class=\"small\">{}</td>\
             <td class=\"small\">{}</td><td class=\"small\">{}</td><td class=\"n r\">{}</td></tr>",
            row_classes(r, &filtered),
            esc(&r.id),
            esc(&r.workbook),
            r.scorecard
                .as_deref()
                .map(|s| format!(
                    "<br><a class=\"small\" href=\"{}\">scorecard</a>",
                    esc(&s
                        .replace('\\', "/")
                        .replace("scorecard.json", "scorecard.html"))
                ))
                .unwrap_or_default(),
            r.error
                .as_deref()
                .map(|e| format!("<br><span class=\"small\">{}</span>", esc(e)))
                .unwrap_or_default(),
            r.truth
                .as_ref()
                .map(|t| {
                    let mut cell = esc(&t.line());
                    if !t.domains.is_empty() {
                        let _ = write!(cell, "<br>{}", esc(&t.domains.judged_line()));
                    }
                    if let Some(at) = &r.captured_at {
                        let _ = write!(cell, "<br>captured {}", esc(at));
                    }
                    cell
                })
                .unwrap_or_default(),
            w.planned,
            esc(&joined(&placeholders)),
            esc(&joined(&r.blockers)),
            esc(&checks),
            esc(&time)
        );
    }
    let _ = writeln!(h, "</tbody></table>");
}

/// A row's classes for the page's filters: its result (`unfinished`, never `failed`, for one that
/// did not finish) and `b<i>` for each filtered blocker it has.
fn row_classes(r: &Row, filtered: &[String]) -> String {
    let mut classes = match r.result {
        _ if r.scorecard.is_none() => "unfinished".to_owned(),
        RunResult::Passed => "passed".to_owned(),
        RunResult::PassedWithAcceptedDeviations => "acc".to_owned(),
        RunResult::PassedNotFullyEvaluated => "nfe".to_owned(),
        RunResult::NotFullyCompared => "nfc".to_owned(),
        RunResult::Failed => "failed".to_owned(),
    };
    for (i, key) in filtered.iter().enumerate() {
        if r.blockers.contains_key(key) {
            let _ = write!(classes, " b{i}");
        }
    }
    classes
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::tests::{MEMORY_ERROR, memory_refusal, sheet_with_fused};
    use crate::data::{DataSheet, g1_cause, g1_detail};
    use rfm_ir::gates::{Acceptance, FailedCheck, SheetTooltips, TooltipsLine, TooltipsStatus};
    use rfm_pipeline::fusion::FusedScore;
    use std::path::PathBuf;

    #[test]
    fn undecided_outline_portfolio_points_to_the_reasons() {
        let mut card = card(RunResult::PassedNotFullyEvaluated, Vec::new());
        card.version = rfm_ir::gates::RUN_SCORECARD_VERSION;
        card.unevaluated = vec![crate::score::tests::undecided_outline()];
        let row = row(
            &job("a"),
            &record("a", Some(NOT_FULLY_EVALUATED_EXIT)),
            Some(&card),
            "s",
        );
        let p = summarize(card.tool, "m.toml", vec![row]);
        let text = render(&p);
        let line = text
            .lines()
            .find(|line| line.contains("workbooks without G4a:"))
            .unwrap();
        assert!(
            line.contains("without G4a: the painted outline is undecided; see the reasons in G4a"),
            "{line}"
        );
        assert!(!text.contains("for want of an input"));
    }

    #[test]
    fn a_blocker_line_gives_its_lane_and_construct() {
        assert_eq!(
            construct_of("P012 tableCalc: RANK over a pane"),
            Some(("data", "tableCalc"))
        );
        assert_eq!(
            construct_of("drawing: measureValues"),
            Some(("drawing", "measureValues"))
        );
        assert_eq!(construct_of("no construct here"), None);
    }

    fn sheet(name: &str, planned: bool, layer: &str, outcome: GateOutcome) -> WorksheetScore {
        WorksheetScore {
            worksheet: name.into(),
            planned,
            blockers: if planned {
                Vec::new()
            } else {
                vec![
                    format!("P001 tableCalc: {name}"),
                    "drawing: measureValues".into(),
                ]
            },
            data_complete: None,
            warnings: Vec::new(),
            component: None,
            layer: Some(layer.into()),
            query: Some(format!("{name}-q")),
            query_print: None,
            dax: planned,
            rows: None,
            query_ms: None,
            g1: planned.then_some(GateOutcome::Pass),
            g1_cause: None,
            g1_detail: None,
            fused_failure: None,
            fused_detail: None,
            g1_evidence: None,
            reads_clock: false,
            g4a_fixture: Some(GateOutcome::Pass),
            g4a_live: planned.then_some(outcome),
            painted_outlines_fixture: Vec::new(),
            painted_outlines_live: Vec::new(),
            live_data: planned.then_some(GateOutcome::Pass),
            live_mismatches: Vec::new(),
            module: None,
            unserved: Vec::new(),
            unserved_causes: BTreeMap::new(),
            omissions: Vec::new(),
            conformance: None,
            changed_by_hand: false,
            g3_fixture: None,
            g3_live: None,
            tooltips: Some(agreeing()),
            domains: None,
        }
    }

    fn agreeing() -> SheetTooltips {
        let line = TooltipsLine {
            status: TooltipsStatus::Agreeing,
            compared: 2,
            agreeing: 2,
            differing: 0,
            unpaired: 0,
            outside_window: 0,
            hovered: 2,
            reason: None,
            detail: None,
        };
        SheetTooltips {
            line: line.clone(),
            zones: Vec::new(),
            fixture: Some(line.clone()),
            live: Some(line),
        }
    }

    fn card(result: RunResult, sheets: Vec<WorksheetScore>) -> RunScorecard {
        let json = serde_json::json!({
            "version": 5,
            "tool": {"version": "0", "commit": "c"},
            "workbook": {"file": "w.twbx", "sha256": "s", "viewUrl": "https://e"},
            "passed": result == RunResult::Passed,
            "result": result,
            "tokens": 0,
            "gates": [], "dashboards": [], "worksheets": [], "steps": [],
            "placeholders": {}, "diagnostics": {}, "artifacts": {}
        });
        let mut card: RunScorecard = serde_json::from_value(json).unwrap();
        card.worksheets = sheets;
        card
    }

    fn job(id: &str) -> Job {
        Job {
            id: id.into(),
            workbook: PathBuf::from(format!("books/{id}.twbx")),
            view_url: "https://e".into(),
            capture: None,
            capture_view: None,
            evidence: None,
            evidence_pending: None,
            capture_target: None,
            evidence_target: None,
            staging_id: None,
            model_id: None,
            workspace: None,
            lakehouse: None,
            no_stage: false,
            time_zones: Vec::new(),
            control: false,
            sample: None,
        }
    }

    fn record(id: &str, exit: Option<i32>) -> Record {
        Record {
            id: id.into(),
            key: "k".into(),
            exit,
            error: None,
            seconds: 10.0,
            reused: false,
        }
    }

    const MEMORY_DETAIL: &str = "queryMemoryLimit: Fabric refused the query under its memory \
                                 limit (1024 MB): 30 bytes, 1 aggregate calls";

    fn drawn_worksheet(data: DataSheet) -> WorksheetScore {
        let mut drawn = sheet(&data.name, data.planned, "grammar", GateOutcome::Pass);
        drawn.component = Some("Chart".into());
        drawn.g1 = data.g1;
        drawn.g1_cause = data.cause;
        drawn.g1_detail = data.detail;
        drawn.fused_failure = data.fused_failure;
        drawn.fused_detail = data.fused_detail;
        drawn
    }

    fn assert_query_truth(
        card: &RunScorecard,
        index: usize,
        expected: Verdict,
        cause: &str,
        failure: &str,
        detail: &str,
    ) {
        let sheet = &card.worksheets[index];
        assert_eq!(verdict(sheet), (expected, Some(cause.to_owned())));
        assert_eq!(failure_class(sheet), Some(failure));
        let row = TruthSheet::of("a", sheet, card);
        assert_eq!(
            (
                row.verdict.as_str(),
                row.reason.as_deref(),
                row.failure.as_deref(),
                row.detail.as_deref(),
                row.g1,
            ),
            (
                expected.as_str(),
                Some(cause),
                Some(failure),
                Some(detail),
                sheet.g1,
            )
        );
    }

    #[test]
    fn query_truth_counts_both_members_of_a_memory_refused_fused_query() {
        let members = [
            ("A".into(), Some(GateOutcome::Pass)),
            ("B".into(), Some(GateOutcome::Pass)),
        ];
        let fused = [FusedScore::failed(
            "fused-1",
            &members,
            MEMORY_ERROR.into(),
            Some(memory_refusal()),
        )];
        let detail = format!("`fused-1`: {MEMORY_DETAIL}");
        let sheets = members
            .iter()
            .map(|(name, _)| drawn_worksheet(sheet_with_fused(name, GateOutcome::Pass, &fused)))
            .collect();
        let card = card(RunResult::Failed, sheets);
        for index in 0..2 {
            assert_query_truth(
                &card,
                index,
                Verdict::Refused,
                "queryMemoryLimit",
                "queryMemoryLimit",
                &detail,
            );
        }
        assert_eq!(
            Truth::of(&card).causes,
            BTreeMap::from([("refused queryMemoryLimit".to_owned(), 2)])
        );
    }

    #[test]
    fn query_truth_counts_a_fused_syntax_error_as_a_refusal() {
        let error = "the DAX query failed (HTTP 400): a syntax error";
        let fused = [FusedScore::failed(
            "fused-1",
            &[("A".into(), Some(GateOutcome::Pass))],
            error.into(),
            None,
        )];
        let sheet = drawn_worksheet(sheet_with_fused("A", GateOutcome::Pass, &fused));
        let card = card(RunResult::Failed, vec![sheet]);
        assert_query_truth(
            &card,
            0,
            Verdict::Refused,
            "queryError",
            "queryError",
            &format!("`fused-1`: {error}"),
        );
        assert_eq!(
            Truth::of(&card).causes,
            BTreeMap::from([("refused queryError".to_owned(), 1)])
        );
    }

    #[test]
    fn query_truth_excludes_strength_of_a_fused_timeout() {
        let mut member = drawn_worksheet(sheet_with_fused("A", GateOutcome::Pass, &[]));
        member.g1_evidence = Some(Evidence {
            strength: Strength::Varying,
            trivial: false,
        });
        member.fused_failure = Some("queryTimedOut".into());
        let truth = Truth::of(&card(RunResult::Failed, vec![member]));
        assert_eq!(truth.causes.get("fail queryTimedOut"), Some(&1));
        assert_eq!(truth.strength, Strengths::default());
    }

    #[test]
    fn query_truth_keeps_a_members_own_failed_g1_and_detail() {
        let own_detail = "rows oracle=3 candidate=2";
        let fused = [FusedScore::failed(
            "fused-1",
            &[("C".into(), Some(GateOutcome::Fail))],
            MEMORY_ERROR.into(),
            Some(memory_refusal()),
        )];
        let mut data = sheet_with_fused("C", GateOutcome::Fail, &fused);
        data.cause = Some("rowCount".into());
        data.detail = Some(own_detail.into());
        let detail = format!("`fused-1`: {MEMORY_DETAIL}");
        let card = card(RunResult::Failed, vec![drawn_worksheet(data)]);
        assert_query_truth(
            &card,
            0,
            Verdict::Fail,
            "rowCount",
            "wrongValues",
            own_detail,
        );
        assert_eq!(
            Truth::of(&card).causes,
            BTreeMap::from([("fail rowCount".to_owned(), 1)])
        );
        let recorded = serde_json::to_value(&card.worksheets[0]).unwrap();
        assert_eq!(recorded["fusedFailure"], "queryMemoryLimit");
        assert_eq!(recorded["fusedDetail"], detail);
    }

    #[test]
    fn query_truth_counts_a_worksheets_own_memory_refusal() {
        let failure = memory_refusal();
        let mut data = sheet_with_fused("A", GateOutcome::Fail, &[]);
        data.cause = g1_cause(data.g1, Some(failure.class()), &[], None, None);
        data.detail = g1_detail(data.g1, Some(&failure), None, None);
        let card = card(RunResult::Failed, vec![drawn_worksheet(data)]);
        assert_query_truth(
            &card,
            0,
            Verdict::Refused,
            "queryMemoryLimit",
            "queryMemoryLimit",
            MEMORY_DETAIL,
        );
        assert_eq!(
            Truth::of(&card).causes,
            BTreeMap::from([("refused queryMemoryLimit".to_owned(), 1)])
        );
        let recorded = serde_json::to_value(&card.worksheets[0]).unwrap();
        assert!(recorded.get("fusedFailure").is_none());
    }

    #[test]
    fn the_truth_table_counts_what_the_tool_called_ready_by_g1_and_cause() {
        let drawn = |name: &str, g1: Option<GateOutcome>, cause: Option<&str>| {
            let mut s = sheet(name, true, "grammar", GateOutcome::Pass);
            s.component = Some("Chart".into());
            s.g1 = g1;
            s.g1_cause = cause.map(str::to_owned);
            s
        };
        let blocked = |name: &str, lines: &[&str]| {
            let mut s = drawn(name, None, None);
            s.planned = false;
            s.dax = false;
            s.blockers = lines.iter().map(|l| (*l).to_owned()).collect();
            s
        };
        let mut hidden = drawn("hidden", Some(GateOutcome::Pass), None);
        hidden.component = None;
        hidden.layer = None;
        let mut placeholder = drawn("placeholder", Some(GateOutcome::Fail), Some("rowCount"));
        placeholder.layer = Some("placeholder".into());
        let card = card(
            RunResult::Failed,
            vec![
                drawn("right", Some(GateOutcome::Pass), None),
                drawn(
                    "wrong",
                    Some(GateOutcome::Fail),
                    Some("rowCount+missingGroups"),
                ),
                drawn("slow", Some(GateOutcome::Fail), Some("queryTimedOut")),
                drawn("rejected", None, Some("queryError")),
                drawn(
                    "unseen",
                    Some(GateOutcome::NotEvaluable),
                    Some("worksheetNotFound"),
                ),
                drawn("no capture", None, None),
                blocked("cased", &["PLN0006 caseVariants: keys differ in case"]),
                blocked(
                    "cased and calc",
                    &["PLN0006 caseVariants: m", "PLN0001 tableCalc: m"],
                ),
                blocked("drawing only", &["drawing: measureValues"]),
                hidden,
                placeholder,
            ],
        );
        let t = Truth::of(&card);
        assert_eq!(
            (
                t.ready,
                t.pass,
                t.fail,
                t.refused,
                t.not_judged,
                t.blocked_at_run,
                t.blocked_at_plan
            ),
            (7, 1, 2, 1, 2, 1, 1)
        );
        assert_eq!(
            t.ready,
            t.pass + t.fail + t.refused + t.not_judged + t.blocked_at_run
        );
        assert_eq!((t.others_pass, t.others_fail), (1, 1));
        assert_eq!(
            t.causes,
            BTreeMap::from([
                ("blockedAtPlan caseVariants+tableCalc".to_owned(), 1),
                ("blockedAtRun caseVariants".to_owned(), 1),
                ("fail queryTimedOut".to_owned(), 1),
                ("fail rowCount+missingGroups".to_owned(), 1),
                ("notJudged notRun".to_owned(), 1),
                ("notJudged worksheetNotFound".to_owned(), 1),
                ("refused queryError".to_owned(), 1),
            ])
        );
        let p = summarize(
            ToolIdentity {
                version: "0".into(),
                commit: "c".into(),
            },
            "m.toml",
            vec![row(
                &job("a"),
                &record("a", Some(1)),
                Some(&card),
                "a/scorecard.json",
            )],
        );
        assert_eq!(p.truth, t);
        let lines = truth_lines(&p);
        assert_eq!(
            lines[0],
            "truth: ready 7: 1 pass, 2 fail, 1 refused, 2 not judged, 0 tooltips not judged, 1 \
             blocked at run; 1 blocked at plan"
        );
        let page = render(&p);
        assert!(page.find("Truth table") < page.find("<h2>Worksheets</h2>"));

        // Worksheet by worksheet: the reason and its detail, the clock and the capture's instant.
        let mut card = card;
        card.captured_at = Some("2030-01-01T00:00:00Z".into());
        card.worksheets[1].g1_detail = Some("rows oracle=3 candidate=2".into());
        card.worksheets[0].reads_clock = true;
        let of = |i: usize| TruthSheet::of("a", &card.worksheets[i], &card);
        let right = of(0);
        assert_eq!(
            (right.verdict.as_str(), right.ready, right.reads_clock),
            ("pass", true, true)
        );
        assert_eq!(right.captured_at.as_deref(), Some("2030-01-01T00:00:00Z"));
        // How the query failed, so that a reader need not join the data path's scorecard: a
        // guard's refusal shows no value, which is not a wrong one.
        let failures: Vec<Option<String>> = (0..5).map(|i| of(i).failure).collect();
        assert_eq!(
            failures,
            [
                None,
                Some("wrongValues".into()),
                Some("queryTimedOut".into()),
                Some("queryError".into()),
                None
            ]
        );
        let mut guarded = card.worksheets[1].clone();
        guarded.g1_cause = Some("refused".into());
        assert_eq!(failure_class(&guarded), Some("refused"));
        let wrong = of(1);
        assert_eq!(
            (wrong.reason.as_deref(), wrong.detail.as_deref()),
            (
                Some("rowCount+missingGroups"),
                Some("rows oracle=3 candidate=2")
            )
        );
        let at_plan = of(7);
        assert_eq!(
            (at_plan.verdict.as_str(), at_plan.ready),
            ("blockedAtPlan", false)
        );
        assert_eq!(
            at_plan.detail.as_deref(),
            Some("PLN0006 caseVariants: m; PLN0001 tableCalc: m")
        );
        let drawing = of(8);
        assert_eq!(
            (
                drawing.verdict.as_str(),
                drawing.reason.as_deref(),
                drawing.detail.as_deref()
            ),
            (
                "notReady",
                Some("measureValues"),
                Some("drawing: measureValues")
            )
        );
        let hidden = of(9);
        assert_eq!(
            (hidden.reason.as_deref(), hidden.detail.as_deref()),
            (Some("notDrawn"), Some("the app draws no component for it"))
        );

        // A control the manifest marks is counted apart, in the truth table and in migrated.
        let mut control = job("b");
        control.control = true;
        let mut rows = vec![
            row(
                &job("a"),
                &record("a", Some(1)),
                Some(&card),
                "a/scorecard.json",
            ),
            row(
                &control,
                &record("b", Some(1)),
                Some(&card),
                "b/scorecard.json",
            ),
        ];
        assert!(!rows[0].control && rows[1].control);
        for r in &mut rows {
            r.migrated = Some(Wholly {
                wholly: true,
                ..Wholly::default()
            });
        }
        let p = summarize(
            ToolIdentity {
                version: "0".into(),
                commit: "c".into(),
            },
            "m.toml",
            rows,
        );
        assert_eq!(p.truth, t);
        assert_eq!(p.controls.as_ref(), Some(&t));
        assert_eq!(p.portfolio_rows(), 1);
        assert_eq!(
            p.migrated.as_ref().map(|m| (m.workbooks, m.wholly)),
            Some((1, 1))
        );
        let lines = truth_lines(&p);
        assert!(
            lines
                .iter()
                .any(|l| l.starts_with("  controls (1 workbooks, apart): ready 7:"))
        );
        assert!(lines.iter().any(|l| l.contains("b (control)")));
        assert!(render(&p).contains("Controls (1 workbooks the manifest marks"));
    }

    #[test]
    fn a_text_extreme_refusal_is_blocked_at_run_by_name_not_failed() {
        let mut held = sheet("held", true, "grammar", GateOutcome::Pass);
        held.component = Some("Bars".into());
        held.g1 = None;
        held.g1_cause = None;
        held.blockers =
            vec!["PLN0202 textExtremeUndecided: a partition holds more than one text".into()];
        assert_eq!(
            verdict(&held),
            (
                Verdict::BlockedAtRun,
                Some("textExtremeUndecided".to_owned())
            )
        );
        let card = card(RunResult::Failed, vec![held]);
        let t = Truth::of(&card);
        assert_eq!((t.ready, t.pass, t.fail, t.blocked_at_run), (1, 0, 0, 1));
        assert_eq!(
            t.causes,
            BTreeMap::from([("blockedAtRun textExtremeUndecided".to_owned(), 1)])
        );
    }

    #[test]
    fn a_planned_map_its_run_holds_back_is_blocked_at_run_and_not_built() {
        let mut map = sheet("map", true, "grammar", GateOutcome::Pass);
        map.component = Some("MapChart".into());
        map.g1 = Some(GateOutcome::Fail);
        map.g1_cause = Some("geographicPosition".into());
        map.blockers = vec![
            "PLN0107 geocode:unplacedMembers: 28 of 201 marks with a place have no generated \
             coordinates"
                .into(),
        ];
        let mut placed = map.clone();
        placed.worksheet = "placed".into();
        placed.blockers.clear();
        placed.g1 = Some(GateOutcome::Pass);
        placed.g1_cause = None;
        assert_eq!(
            verdict(&map),
            (Verdict::BlockedAtRun, Some("geocode".to_owned()))
        );
        assert_eq!(verdict(&placed), (Verdict::Pass, None));
        let card = card(RunResult::Failed, vec![map.clone(), placed.clone()]);
        assert_eq!(classify(&map, &card), Class::Failing);
        assert_eq!(classify(&placed, &card), Class::Passing);
        let t = Truth::of(&card);
        assert_eq!((t.ready, t.pass, t.blocked_at_run), (2, 1, 1));
        assert_eq!(
            t.causes,
            BTreeMap::from([("blockedAtRun geocode".to_owned(), 1)])
        );
        let row = TruthSheet::of("a", &card.worksheets[0], &card);
        assert_eq!(
            (row.verdict.as_str(), row.ready, row.reason.as_deref()),
            ("blockedAtRun", true, Some("geocode"))
        );
        assert!(row.detail.is_some_and(|d| d.contains("28 of 201")));
        // Only a planned worksheet is held; an unplanned one is blocked at run as before.
        let mut unplanned = map;
        unplanned.planned = false;
        unplanned.dax = false;
        assert_eq!(held(&unplanned), None);
        assert_eq!(
            verdict(&unplanned),
            (Verdict::BlockedAtRun, Some("geocode".to_owned()))
        );
    }

    #[test]
    fn a_worksheet_planned_before_the_data_path_stopped_is_ready_and_blocked_at_run() {
        let mut stopped = sheet("stopped", true, "grammar", GateOutcome::Pass);
        stopped.component = Some("Bars".into());
        stopped.dax = false;
        stopped.g1 = None;
        stopped.blockers = vec![
            "run dataStopped: the data path stopped before its query ran: cannot build the \
             model: two data sources have a model table named `Sheet1`"
                .into(),
        ];
        let mut unplanned = sheet("unplanned", false, "grammar", GateOutcome::Pass);
        unplanned.component = Some("Text".into());
        unplanned.dax = false;
        unplanned.g1 = None;
        assert_eq!(
            verdict(&stopped),
            (Verdict::BlockedAtRun, Some("dataStopped".to_owned()))
        );
        assert_eq!(verdict(&unplanned).0, Verdict::BlockedAtPlan);
        let card = card(RunResult::Failed, vec![stopped, unplanned]);
        let t = Truth::of(&card);
        assert_eq!((t.ready, t.blocked_at_run), (1, 1));
        let row = TruthSheet::of("a", &card.worksheets[0], &card);
        assert_eq!(
            (
                row.verdict.as_str(),
                row.ready,
                row.planned,
                row.reason.as_deref()
            ),
            ("blockedAtRun", true, true, Some("dataStopped"))
        );
        assert!(row.detail.is_some_and(|d| d.contains("`Sheet1`")));
    }

    #[test]
    fn the_modules_gate_counts_its_unserved_states_apart_from_conformance() {
        let mut partial = sheet("u", true, "grammar", GateOutcome::Pass);
        partial.module = Some(rfm_ir::plan::ModuleStatus::Partial);
        partial.unserved = vec!["module:null".into(), "module:over".into()];
        let mut c = card(RunResult::Failed, vec![partial]);
        let check = |check: &str| FailedCheck {
            gate: GateId::Modules,
            mode: None,
            subject: "u".into(),
            check: check.into(),
            message: "m".into(),
            accepted: None,
        };
        c.failed_checks = vec![
            check("module:null"),
            check("module:over"),
            check(rfm_ir::gates::MODULE_CONFORMANCE_CHECK),
        ];
        let rows = vec![
            row(
                &job("a"),
                &record("a", Some(1)),
                Some(&c),
                "workbooks/a/scorecard.json",
            ),
            row(
                &job("b"),
                &record("b", Some(1)),
                Some(&c),
                "workbooks/b/scorecard.json",
            ),
        ];
        let tool = ToolIdentity {
            version: "0".into(),
            commit: "c".into(),
        };
        let p = summarize(tool, "m.toml", rows);
        let modules = p
            .failed_checks
            .iter()
            .find(|g| g.gate == gate_name(GateId::Modules, None))
            .unwrap();
        assert_eq!(
            (modules.checks, modules.unserved, modules.workbooks),
            (6, 4, 2),
            "two conformance failures, which the modules report lists, and four unserved states"
        );
        assert!(render(&p).contains(">6 (4 unserved states)<"));
    }

    #[test]
    fn the_portfolio_totals_ranks_the_work_plan_and_keeps_accepted_apart() {
        let drawn = |name, outcome| {
            let mut s = sheet(name, true, "grammar", outcome);
            s.component = Some("Chart".into());
            s
        };
        let passed = card(RunResult::Passed, vec![drawn("a1", GateOutcome::Pass)]);
        let mut accepted = card(
            RunResult::PassedWithAcceptedDeviations,
            vec![drawn("b1", GateOutcome::Fail)],
        );
        accepted.failed_checks = vec![FailedCheck {
            gate: GateId::G4a,
            mode: Some(DataMode::Live),
            subject: "b1".into(),
            check: "data".into(),
            message: "m".into(),
            accepted: Some(Acceptance {
                reason: "r".into(),
                accepted_by: "A".into(),
            }),
        }];
        let mut failed = card(
            RunResult::Failed,
            vec![
                sheet("c1", false, "placeholder", GateOutcome::Pass),
                sheet("c2", false, "placeholder", GateOutcome::Pass),
                drawn("c3", GateOutcome::NotEvaluable),
            ],
        );
        failed.placeholders = BTreeMap::from([("measureValues".into(), 2)]);
        failed.failures = vec!["worksheet c1: no query is planned".into()];
        let rows = vec![
            row(
                &job("a"),
                &Record {
                    reused: true,
                    ..record("a", Some(0))
                },
                Some(&passed),
                "workbooks/a/scorecard.json",
            ),
            row(
                &job("b"),
                &record("b", Some(3)),
                Some(&accepted),
                "workbooks/b/scorecard.json",
            ),
            row(
                &job("c"),
                &record("c", Some(1)),
                Some(&failed),
                "workbooks/c/scorecard.json",
            ),
            row(
                &job("d"),
                &record("d", Some(101)),
                None,
                "workbooks/d/scorecard.json",
            ),
        ];
        let tool = ToolIdentity {
            version: "0".into(),
            commit: "c".into(),
        };
        let p = summarize(tool, "m.toml", rows);
        assert_eq!(
            p.results,
            Results {
                passed: 1,
                passed_with_accepted_deviations: 1,
                passed_not_fully_evaluated: 0,
                failed: 1,
                did_not_finish: 1
            }
        );
        assert_eq!(result(&p), RunResult::Failed);
        assert_eq!(
            p.worksheets,
            Worksheets {
                visible: 5,
                planned: 3,
                with_query: 3,
                drawn: 3,
                placeholders: 2,
                passing: 1,
                accepted: 1,
                failing: 2,
                not_evaluated: 1,
                not_evaluated_causes: BTreeMap::from([("g4a live notEvaluable".to_owned(), 1)]),
                tooltips: TooltipCounts {
                    agreeing: 3,
                    not_evaluated: 2,
                    causes: BTreeMap::from([("queryNotRun".to_owned(), 2)]),
                    compared: 6,
                    compared_agreeing: 6,
                    ..TooltipCounts::default()
                },
                ..Worksheets::default()
            }
        );
        let plan: Vec<(&str, &str, usize, usize)> = p
            .blockers
            .iter()
            .map(|c| (c.lane.as_str(), c.construct.as_str(), c.count, c.workbooks))
            .collect();
        assert_eq!(
            plan,
            [
                ("data", "tableCalc", 2, 1),
                ("drawing", "measureValues", 2, 1)
            ]
        );
        assert_eq!(p.failed_checks[0].gate, "G4a (live)");
        assert_eq!(
            (p.failed_checks[0].checks, p.failed_checks[0].accepted),
            (1, 1)
        );
        assert!(
            p.rows[3]
                .error
                .as_deref()
                .unwrap()
                .contains("exited with 101")
        );
        // A reused run keeps its own time on its row; the batch spent none on it.
        assert_eq!((p.rows[0].seconds, p.seconds), (10.0, 30.0));

        let page = render(&p);
        assert!(page.contains(&format!("style-src '{}'", style_hash(&page_style()))));
        // The filters: one radio per result, one per construct of the work plan, no script.
        assert!(page.contains("id=\"r-failed\"") && page.contains("id=\"b-0\""));
        assert!(page.contains("<label for=\"b-0\"><code>"));
        assert!(!page.contains("<script") && !page.contains("src="));
        assert_eq!(
            page.matches("href=").count(),
            page.matches("href=\"workbooks/").count(),
            "links only to the runs' own pages"
        );
        assert!(page.contains("href=\"workbooks/a/scorecard.html\""));
        let at = |s: &str| page.find(s).unwrap();
        assert!(
            at("<b>c</b>") < at("<b>b</b>") && at("<b>b</b>") < at("<b>a</b>"),
            "failed first"
        );
        assert!(page.contains("did not finish"));
    }

    #[test]
    fn each_worksheet_is_in_one_class_and_unserved_states_are_not_failures() {
        let drawn = |name, outcome| {
            let mut s = sheet(name, true, "grammar", outcome);
            s.component = Some("Chart".into());
            s
        };
        let passing = drawn("p", GateOutcome::Pass);
        let mut unserved = drawn("u", GateOutcome::Pass);
        unserved.module = Some(rfm_ir::plan::ModuleStatus::Partial);
        unserved.unserved = vec!["module:null".into(), "module:over".into()];
        unserved.unserved_causes = BTreeMap::from([(
            "actionFilter".to_owned(),
            vec!["module:null".to_owned(), "module:over".to_owned()],
        )]);
        let mut omitted = drawn("o", GateOutcome::Pass);
        omitted.omissions = vec!["totals".into()];
        let mut clock = drawn("k", GateOutcome::Pass);
        clock.g1 = Some(GateOutcome::NotEvaluable);
        clock.g1_cause = Some("clockZoneUndecided".into());
        let mut wrong = drawn("w", GateOutcome::Fail);
        wrong.module = unserved.module;
        wrong.unserved = vec!["module:null".into()];
        wrong.unserved_causes =
            BTreeMap::from([("actionFilter".to_owned(), vec!["module:null".to_owned()])]);
        let mut c = card(
            RunResult::Failed,
            vec![passing, unserved, omitted, clock, wrong],
        );
        let module_check = |subject: &str, check: &str| FailedCheck {
            gate: GateId::Modules,
            mode: None,
            subject: subject.into(),
            check: check.into(),
            message: "the module does not serve this state; serving it needs actionFilter".into(),
            accepted: None,
        };
        c.failed_checks = vec![
            module_check("u", "module:null"),
            module_check("u", "module:over"),
            module_check("w", "module:null"),
            FailedCheck {
                gate: GateId::G4a,
                mode: Some(DataMode::Live),
                subject: "w".into(),
                check: "data".into(),
                message: "m".into(),
                accepted: None,
            },
        ];
        let classes: Vec<String> = c.worksheets.iter().map(|s| class_label(s, &c)).collect();
        assert_eq!(
            classes,
            [
                "passing",
                "passingUnserved 2",
                "failing",
                "notEvaluated",
                "failing"
            ]
        );
        let w = worksheets(&c);
        assert_eq!(
            w.line(),
            "worksheets 5: 1 passing, 1 passing with 2 states unserved by name, 0 passing with \
             tooltips not evaluated, 0 accepted, 2 failing, 1 not evaluated"
        );
        assert_eq!(
            w.not_evaluated_causes,
            BTreeMap::from([("g1 clockZoneUndecided".to_owned(), 1)])
        );

        // Accepting the unserved states by cause does not move the worksheet out of its class.
        for check in &mut c.failed_checks[..2] {
            check.accepted = Some(Acceptance {
                reason: "r".into(),
                accepted_by: "A".into(),
            });
        }
        assert_eq!(classify(&c.worksheets[1], &c), Class::PassingUnserved);
    }

    #[test]
    fn a_worksheet_passes_only_with_its_tooltips_compared_and_agreeing() {
        let with = |name: &str, status: TooltipsStatus, reason: Option<&str>| {
            let mut s = sheet(name, true, "grammar", GateOutcome::Pass);
            s.component = Some("Chart".into());
            let t = s.tooltips.as_mut().unwrap();
            t.line.status = status;
            t.line.reason = reason.map(str::to_owned);
            t.zones = vec![format!("D/{name}-zone")];
            s
        };
        let mut c = card(
            RunResult::Failed,
            vec![
                with("agree", TooltipsStatus::Agreeing, None),
                with("off", TooltipsStatus::SwitchedOff, None),
                with("missed", TooltipsStatus::NotEvaluated, Some("hoverMissed")),
                with("differ", TooltipsStatus::Differing, None),
                with("accepted", TooltipsStatus::Differing, None),
                with("none", TooltipsStatus::AppShowsNone, None),
            ],
        );
        let tooltip_check = |zone: &str, accepted: bool| FailedCheck {
            gate: GateId::G4c,
            mode: Some(DataMode::Live),
            subject: format!("D/{zone}"),
            check: "tooltips".into(),
            message: "m".into(),
            accepted: accepted.then(|| Acceptance {
                reason: "r".into(),
                accepted_by: "A".into(),
            }),
        };
        c.failed_checks = vec![
            tooltip_check("differ-zone", false),
            tooltip_check("accepted-zone", true),
        ];
        let classes: Vec<String> = c.worksheets.iter().map(|s| class_label(s, &c)).collect();
        assert_eq!(
            classes,
            [
                "passing",
                "passing",
                "passingTooltipsUnjudged",
                "failing",
                "accepted",
                "failing"
            ]
        );
        let w = worksheets(&c);
        assert_eq!(w.passing_tooltips_unjudged, 1);
        assert_eq!(
            (
                w.tooltips.agreeing,
                w.tooltips.switched_off,
                w.tooltips.differing,
                w.tooltips.app_shows_none
            ),
            (1, 1, 2, 1)
        );
        assert_eq!(
            w.tooltips.causes,
            BTreeMap::from([("hoverMissed".to_owned(), 1)])
        );
        let verdicts: Vec<String> = c
            .worksheets
            .iter()
            .map(|s| {
                let (v, cause) = verdict(&{
                    let mut s = s.clone();
                    s.component = Some("Chart".into());
                    s
                });
                format!("{} {}", v.as_str(), cause.unwrap_or_default())
            })
            .collect();
        assert_eq!(
            verdicts,
            [
                "pass ",
                "pass ",
                "tooltipsNotJudged hoverMissed",
                "fail tooltips",
                "fail tooltips",
                "fail tooltips:appShowsNone"
            ]
        );

        // A scorecard before version 5 did not record tooltips: never passing, and keyed by its
        // class as it was then, so that a move out of it reads as newly measured.
        let mut old = card(
            RunResult::Passed,
            vec![sheet("p", true, "grammar", GateOutcome::Pass)],
        );
        old.version = 3;
        old.worksheets[0].tooltips = None;
        assert_eq!(
            classify(&old.worksheets[0], &old),
            Class::PassingTooltipsUnjudged
        );
        assert_eq!(
            class_label(&old.worksheets[0], &old),
            "passing (tooltips unrecorded)"
        );
        // So did version 4 (the prints a stale row is found by), which is still read.
        old.version = 4;
        assert_eq!(
            classify(&old.worksheets[0], &old),
            Class::PassingTooltipsUnjudged
        );
    }

    #[test]
    fn unpaired_portfolio_counts_a_blocked_worksheet_as_query_not_run() {
        let mut blocked = sheet("blocked", true, "grammar", GateOutcome::Pass);
        blocked.component = Some("Chart".into());
        blocked.dax = false;
        blocked.g1 = None;
        blocked.blockers =
            vec!["run dataStopped: the data path stopped before its query ran".into()];
        let line = &mut blocked.tooltips.as_mut().unwrap().line;
        line.status = TooltipsStatus::Differing;
        line.agreeing = 1;
        line.differing = 1;
        assert_eq!(verdict(&blocked).0, Verdict::BlockedAtRun);
        assert_eq!(tooltips_cause(&blocked).as_deref(), Some("queryNotRun"));
        let mut counts = TooltipCounts::default();
        counts.count(&blocked);
        assert_eq!(counts.not_evaluated, 1);
        assert_eq!(counts.causes, BTreeMap::from([("queryNotRun".into(), 1)]));
        assert_eq!((counts.compared, counts.compared_agreeing), (0, 0));
    }

    #[test]
    fn unpaired_portfolio_fails_a_worksheet_with_a_fixture_mark_window_finding() {
        let mut s = sheet("s", true, "grammar", GateOutcome::Pass);
        s.component = Some("Chart".into());
        let t = s.tooltips.as_mut().unwrap();
        let mut fixture = serde_json::to_value(&t.fixture).unwrap();
        fixture["unpaired"] = serde_json::json!(1);
        fixture["outsideWindow"] = serde_json::json!(1);
        t.fixture = Some(serde_json::from_value(fixture).unwrap());
        assert_eq!(verdict(&s), (Verdict::Fail, Some("markWindow".into())));
        let c = card(RunResult::Failed, vec![s]);
        assert_eq!(classify(&c.worksheets[0], &c), Class::Failing);
    }

    #[test]
    fn right_rows_are_counted_by_the_strength_of_their_pass_and_an_old_table_has_none() {
        use rfm_ir::gates::{Evidence, Strength};
        let right = |name: &str, evidence: Option<(Strength, bool)>| {
            let mut s = sheet(name, true, "grammar", GateOutcome::Pass);
            s.component = Some("Chart".into());
            s.g1_evidence = evidence.map(|(strength, trivial)| Evidence { strength, trivial });
            s
        };
        let mut wrong = right("wrong", None);
        wrong.g1 = Some(GateOutcome::Fail);
        // Right with a tooltip that differs, and right with its tooltips not compared.
        let mut differ = right("differ", Some((Strength::Varying, false)));
        differ.tooltips.as_mut().unwrap().line.status = TooltipsStatus::Differing;
        let mut missed = right("missed", Some((Strength::Single, false)));
        let line = &mut missed.tooltips.as_mut().unwrap().line;
        line.status = TooltipsStatus::NotEvaluated;
        line.reason = Some("hoverMissed".into());
        let c = card(
            RunResult::Failed,
            vec![
                right("v", Some((Strength::Varying, false))),
                right("c", Some((Strength::Constant, false))),
                right("t", Some((Strength::Constant, true))),
                right("s", Some((Strength::Single, false))),
                right("k", Some((Strength::KeysOnly, false))),
                right("old", None),
                wrong,
                differ,
                missed,
            ],
        );
        let t = Truth::of(&c);
        assert_eq!((t.pass, t.fail, t.tooltips_not_judged), (6, 2, 1));
        assert_eq!(
            t.strength,
            Strengths {
                varying: 2,
                constant: 2,
                constant_trivial: 1,
                single: 2,
                keys_only: 1,
                not_recorded: 1,
            }
        );
        assert_eq!(
            t.strength.line(),
            "right by strength: 2 varying, 2 constant (1 of them only 0, 1, 100 or missing), 2 \
             single row, 1 keys only, 1 not recorded"
        );
        let row = TruthSheet::of("a", &c.worksheets[2], &c);
        assert_eq!(
            (row.strength, row.strength_trivial),
            (Some(Strength::Constant), true)
        );
        let json = serde_json::to_value(TruthSheet::of("a", &c.worksheets[0], &c)).unwrap();
        assert_eq!(json["strength"], "varying");
        assert!(json.get("strengthTrivial").is_none());
        // A table of version 4 is read, its rows' strength not recorded.
        let mut old = json;
        old.as_object_mut().unwrap().remove("strength");
        let old: TruthSheets =
            serde_json::from_value(serde_json::json!({"version": 4, "rows": [old]})).unwrap();
        assert_eq!(old.rows[0].strength, None);
    }

    #[test]
    fn filter_controls_are_counted_apart_from_g1_and_a_version_5_scorecard_has_no_line() {
        let tool = || ToolIdentity {
            version: "0".into(),
            commit: "c".into(),
        };
        let summary = |card: &RunScorecard| {
            summarize(
                tool(),
                "m.toml",
                vec![row(
                    &job("a"),
                    &record("a", Some(1)),
                    Some(card),
                    "a/scorecard.json",
                )],
            )
        };
        // Version 5: the gate did not run. No line and no column, never "0 compared".
        let old = card(
            RunResult::Passed,
            vec![sheet("a", true, "grammar", GateOutcome::Pass)],
        );
        let p = summary(&old);
        assert!(p.truth.domains.is_empty());
        assert!(
            !truth_lines(&p)
                .iter()
                .any(|l| l.contains("filter controls"))
        );
        assert!(!render(&p).contains("Filter controls"));
        let json = serde_json::to_value(TruthSheet::of("a", &old.worksheets[0], &old)).unwrap();
        assert!(json.get("domains").is_none());
        // Version 6: a worksheet with a control failing on its page and one blocked; another
        // with two passing on the API's domain, one whose capture predates domains and one whose
        // worksheet's filters the capture lacks.
        let mut failing = sheet("a", true, "grammar", GateOutcome::Pass);
        failing.component = Some("Chart".into());
        failing.domains = Some(SheetDomains {
            outcome: GateOutcome::Fail,
            rules: BTreeMap::from([(
                "a".to_owned(),
                DomainCounts {
                    pass: 1,
                    fail: 1,
                    not_evaluable: 0,
                },
            )]),
            not_judged: BTreeMap::from([("blocked".to_owned(), 1)]),
            failures: vec!["[Year]: lists 5, Tableau's page shows 6".into()],
            passed: vec!["[Month]".into()],
        });
        let mut older = sheet("b", true, "grammar", GateOutcome::Pass);
        older.component = Some("Chart".into());
        older.domains = Some(SheetDomains {
            outcome: GateOutcome::Pass,
            rules: BTreeMap::from([(
                "c".to_owned(),
                DomainCounts {
                    pass: 2,
                    fail: 0,
                    not_evaluable: 0,
                },
            )]),
            not_judged: BTreeMap::from([
                (crate::data::DOMAINS_NOT_CAPTURED.to_owned(), 1),
                (crate::data::FILTERS_NOT_CAPTURED.to_owned(), 1),
            ]),
            failures: vec![],
            passed: vec!["[Region]".into(), "[State]".into()],
        });
        let mut new = card(RunResult::Failed, vec![failing, older]);
        new.version = 6;
        let p = summary(&new);
        // G1's counts are unchanged by a failing control.
        assert_eq!((p.truth.ready, p.truth.pass, p.truth.fail), (2, 2, 0));
        // The line's totals are the sum of the worksheet cards, rule by rule and cause by cause,
        // with what the capture lacks counted apart.
        let cards: Vec<&SheetDomains> = new
            .worksheets
            .iter()
            .filter_map(|w| w.domains.as_ref())
            .collect();
        let d = &p.truth.domains;
        assert_eq!(
            d.controls,
            cards.iter().map(|c| c.controls()).sum::<usize>()
        );
        for rule in ["a", "b", "c"] {
            let sum = cards
                .iter()
                .filter_map(|c| c.rules.get(rule))
                .fold(DomainCounts::default(), |s, c| s.plus(*c));
            assert_eq!(
                d.rules.get(rule).copied().unwrap_or_default(),
                sum,
                "{rule}"
            );
        }
        let judged = |cause: &str| {
            cards
                .iter()
                .filter_map(|c| c.not_judged.get(cause))
                .sum::<usize>()
        };
        assert_eq!(d.not_captured, judged(crate::data::DOMAINS_NOT_CAPTURED));
        assert_eq!(
            d.filters_not_captured,
            judged(crate::data::FILTERS_NOT_CAPTURED)
        );
        assert_eq!(
            d.judged(),
            cards
                .iter()
                .flat_map(|c| c.rules.values())
                .map(|c| c.pass + c.fail)
                .sum::<usize>()
        );
        assert_eq!(
            d.not_compared.get("blocked").copied(),
            Some(judged("blocked"))
        );
        for cause in [
            crate::data::DOMAINS_NOT_CAPTURED,
            crate::data::FILTERS_NOT_CAPTURED,
        ] {
            assert!(!d.not_compared.contains_key(cause), "{cause}");
        }
        let line = "filter controls 7: 4 judged / 2 not captured; 3 pass, 1 fail (on 1 \
                    worksheet(s)), 0 not evaluable, 1 not compared, 1 in captures that predate \
                    domains, 1 whose worksheet's filters the capture lacks; by rule a 1 pass 1 \
                    fail, c 2 pass; not compared by cause: blocked 1";
        assert_eq!(d.line(), line);
        let lines = truth_lines(&p);
        assert!(
            lines[0].starts_with("truth: ready 2: 2 pass, 0 fail"),
            "{lines:?}"
        );
        // After G1's lines: the truth line and its strengths.
        assert!(lines[1].starts_with("  right by strength"), "{lines:?}");
        assert_eq!(lines[2], format!("  {line}"));
        // The workbook's own row says how many were judged and how many the capture lacks.
        assert!(
            lines
                .iter()
                .any(|l| l.ends_with("; filter controls 4 judged / 2 not captured")),
            "{lines:?}"
        );
        let html = render(&p);
        assert!(html.contains("Filter controls 7: 4 judged / 2 not captured"));
        assert!(html.contains("<br>filter controls 4 judged / 2 not captured"));
        let row = TruthSheet::of("a", &new.worksheets[0], &new);
        assert_eq!(row.verdict, "pass");
        assert_eq!(row.domains.map(|d| d.outcome), Some(GateOutcome::Fail));
    }

    #[test]
    fn wholly_migrated_names_its_one_cause_and_proven_needs_every_app_worksheet_to_pass_g1() {
        use rfm_ir::reach::{AppWorksheet, Migrated as Reached, Reach};
        let app = |names: &[&str]| -> Vec<AppWorksheet> {
            names
                .iter()
                .map(|n| AppWorksheet {
                    name: (*n).to_owned(),
                    reach: vec![Reach::Dashboard],
                })
                .collect()
        };
        let mut whole = card(
            RunResult::Passed,
            vec![
                sheet("a", true, "grammar", GateOutcome::Pass),
                sheet("b", true, "grammar", GateOutcome::Pass),
            ],
        );
        whole.migrated = Some(Reached {
            worksheets: app(&["a", "b"]),
            planned: 2,
            plan_worksheets: 2,
            plan_planned: 2,
            app_complete: true,
            causes: BTreeMap::new(),
        });
        let w = Wholly::of(&whole).unwrap();
        assert!(w.wholly && w.plan_wholly && w.proven);
        let mut v4 = whole.clone();
        v4.version = 4;
        assert!(
            !Wholly::of(&v4).unwrap().wholly,
            "a version-4 scorecard records no tooltips"
        );
        // Nor for a worksheet drawn only on a page of its own.
        let mut tab = v4.clone();
        tab.migrated.as_mut().unwrap().worksheets = vec![AppWorksheet {
            name: "a".into(),
            reach: vec![Reach::Tab],
        }];
        let w = Wholly::of(&tab).unwrap();
        assert!(!w.wholly && !w.proven);
        assert_eq!(w.sole_cause().as_deref(), Some("tooltips:unrecorded: 1"));
        let mut unjudged = whole.clone();
        unjudged.version = rfm_ir::gates::RUN_SCORECARD_VERSION;
        unjudged.unevaluated = vec![rfm_ir::gates::Unevaluated {
            gate: GateId::G4c,
            mode: Some(DataMode::Fixture),
            cause: "noEvidence".into(),
            supply: "a view".into(),
        }];
        let w = Wholly::of(&unjudged).unwrap();
        assert!(
            w.wholly && !w.proven,
            "not proven without Tableau's rendered view"
        );
        whole.worksheets[1].g1 = Some(GateOutcome::NotEvaluable);
        let w = Wholly::of(&whole).unwrap();
        assert!(w.wholly && !w.proven, "wholly, not proven");

        let mut totals = whole.clone();
        totals.migrated = Some(Reached {
            app_complete: false,
            causes: BTreeMap::from([("totals".to_owned(), 3)]),
            ..whole.migrated.clone().unwrap()
        });
        let w = Wholly::of(&totals).unwrap();
        assert!(!w.wholly && !w.plan_wholly && !w.proven);
        assert_eq!(w.sole_cause().as_deref(), Some("totals: 3"));
        assert_eq!(Wholly::of(&card(RunResult::Failed, Vec::new())), None);
    }

    #[test]
    fn a_result_the_exit_code_contradicts_is_failed() {
        let passed = card(RunResult::Passed, Vec::new());
        let r = row(&job("a"), &record("a", Some(1)), Some(&passed), "s");
        assert_eq!(r.result, RunResult::Failed);
        let r = row(&job("a"), &record("a", Some(3)), Some(&passed), "s");
        assert_eq!(r.result, RunResult::PassedWithAcceptedDeviations);
    }

    #[test]
    fn zone_visibility_counts_every_condition_of_a_workbook_in_the_portfolio() {
        let mut card = card(RunResult::Failed, Vec::new());
        card.omissions = BTreeMap::from([("zoneVisibility".to_owned(), 2)]);
        let p = summarize(
            ToolIdentity {
                version: "0".into(),
                commit: "c".into(),
            },
            "m.toml",
            vec![row(&job("a"), &record("a", Some(1)), Some(&card), "s")],
        );
        assert_eq!(
            p.omissions,
            [ConstructCount {
                lane: "drawing".into(),
                construct: "zoneVisibility".into(),
                count: 2,
                workbooks: 1,
            }]
        );
        assert!(render(&p).contains("<th>Sheets or dashboard conditions</th>"));
    }

    /// A run left not fully evaluated is its own result in the portfolio, from the exit code or
    /// the scorecard, whichever is stricter: a scorecard before version 5 that compared nothing
    /// with Tableau's rendered view reads so too, and is not proven.
    #[test]
    fn a_run_without_tableaus_rendered_view_is_not_fully_evaluated_in_the_portfolio() {
        assert!(record("a", Some(NOT_FULLY_EVALUATED_EXIT)).finished());
        let mut card = card(RunResult::Passed, Vec::new());
        card.version = rfm_ir::gates::RUN_SCORECARD_VERSION;
        card.result = RunResult::PassedNotFullyEvaluated;
        card.unevaluated = vec![rfm_ir::gates::Unevaluated {
            gate: GateId::G4c,
            mode: Some(DataMode::Fixture),
            cause: "noEvidence".into(),
            supply: "a view".into(),
        }];
        let r = row(
            &job("a"),
            &record("a", Some(NOT_FULLY_EVALUATED_EXIT)),
            Some(&card),
            "s",
        );
        assert_eq!(r.result, RunResult::PassedNotFullyEvaluated);
        assert_eq!(r.unevaluated.len(), 1);
        let r = row(&job("a"), &record("a", Some(0)), Some(&card), "s");
        assert_eq!(r.result, RunResult::PassedNotFullyEvaluated);
        let r = row(&job("a"), &record("a", Some(1)), Some(&card), "s");
        assert_eq!(r.result, RunResult::Failed);
        let p = summarize(
            ToolIdentity {
                version: "0".into(),
                commit: "c".into(),
            },
            "m.toml",
            vec![r.clone(), {
                let mut r = r;
                r.result = RunResult::PassedNotFullyEvaluated;
                r
            }],
        );
        assert_eq!(result(&p), RunResult::Failed);
        assert_eq!(p.results.passed_not_fully_evaluated, 1);

        // A version-4 scorecard that passed without a rendered view, its G4c cards saying so.
        let mut old = card.clone();
        old.version = 4;
        old.result = RunResult::Passed;
        old.unevaluated.clear();
        old.gates = serde_json::from_value(serde_json::json!([{
            "gate": "g4c", "mode": "fixture", "outcome": "notEvaluable",
            "coverage": {"notEvaluable": {"evidenceAbsent": 3}}
        }]))
        .unwrap();
        let r = row(&job("a"), &record("a", Some(0)), Some(&old), "s");
        assert_eq!(r.result, RunResult::PassedNotFullyEvaluated);
        assert_eq!(r.unevaluated[0].cause, "noEvidence");
    }

    #[test]
    fn a_run_cut_off_in_its_directory_is_counted_as_not_finished_never_judged_or_failed() {
        let out = tempfile::tempdir().unwrap();
        let mut drawn = sheet("s1", true, "grammar", GateOutcome::Pass);
        drawn.component = Some("Chart".into());
        let passed = card(RunResult::Passed, vec![drawn]);
        for id in ["a", "b", "c"] {
            let dir = batch::run_dir(out.path(), id);
            util::write_json(&dir.join("scorecard.json"), &passed).unwrap();
        }
        // b: an earlier run's scorecard, and a run started since that was cut off; c: one cut
        // off after a step, its provisional scorecard there; d: a scorecard half written.
        util::write(
            &batch::run_dir(out.path(), "b").join(crate::UNFINISHED),
            crate::UNFINISHED_TEXT.as_bytes(),
        )
        .unwrap();
        util::write_json(
            &batch::run_dir(out.path(), "c").join(crate::PROVISIONAL),
            &serde_json::json!({"provisional": {"after": "g6"}}),
        )
        .unwrap();
        util::write(
            &batch::run_dir(out.path(), "d").join("scorecard.json"),
            b"{\"version\": 5, \"tool\"",
        )
        .unwrap();
        let tool = ToolIdentity {
            version: "0".into(),
            commit: "c".into(),
        };
        let ids = ["a", "b", "c", "d"];
        let p = build(
            tool,
            "m",
            out.path(),
            &ids.map(job),
            &ids.map(|id| record(id, Some(0))),
        );
        assert_eq!(
            p.results,
            Results {
                passed: 1,
                passed_with_accepted_deviations: 0,
                passed_not_fully_evaluated: 0,
                failed: 0,
                did_not_finish: 3
            }
        );
        assert_eq!(
            result(&p),
            RunResult::Failed,
            "a batch with a run unfinished"
        );
        assert_eq!(p.worksheets.visible, 1, "only the finished run's worksheet");
        assert_eq!(p.worksheets.passing, 1);
        for row in &p.rows[1..] {
            assert!(row.scorecard.is_none(), "{}", row.id);
            assert_eq!(row_classes(row, &[]), "unfinished");
        }
        let error = |i: usize| p.rows[i].error.clone().unwrap_or_default();
        assert!(error(1).contains("did not finish"), "{}", error(1));
        assert!(error(2).contains("after the step `g6`"), "{}", error(2));
        assert!(error(3).contains("cannot be read"), "{}", error(3));
        let page = render(&p);
        assert!(
            page.contains("<span class=\"o fail\">0 failed</span>"),
            "{page}"
        );
        assert!(page.contains("<span class=\"o nr\">3 did not finish</span>"));
        assert!(!page.contains("<span class=\"o fail\">did not finish</span>"));
    }

    #[test]
    fn a_truth_row_carried_from_an_earlier_run_says_so_with_the_rules_that_judged_it() {
        let out = tempfile::tempdir().unwrap();
        let ids = ["now", "old", "unrecorded"];
        for (id, rules) in ids.iter().zip([
            crate::rules::digests(),
            BTreeMap::from([("g1".to_owned(), "an earlier g1".to_owned())]),
            BTreeMap::new(),
        ]) {
            let mut c = card(
                RunResult::Passed,
                vec![sheet("s1", true, "grammar", GateOutcome::Pass)],
            );
            c.rules = rules;
            util::write_json(&batch::run_dir(out.path(), id).join("scorecard.json"), &c).unwrap();
        }
        let tool = ToolIdentity {
            version: "0".into(),
            commit: "c".into(),
        };
        let records = ids.map(|id| Record {
            reused: id != "now",
            ..record(id, Some(0))
        });
        let p = build(tool, "m", out.path(), &ids.map(job), &records);
        let truth = truth_sheets(out.path(), &p.rows);
        let this = crate::rules::this_print();
        assert_eq!(truth.rules.as_deref(), Some(this.as_str()));
        assert_eq!(truth.under_other_rules, [1, 1]);
        let carried: Vec<bool> = truth.rows.iter().map(|r| r.carried).collect();
        assert_eq!(carried, [false, true, true]);
        let rules: Vec<&str> = truth
            .rows
            .iter()
            .map(|r| r.judged.as_ref().unwrap().rules.as_str())
            .collect();
        assert_eq!(rules[0], this);
        assert_ne!(rules[1], this);
        assert_eq!(rules[2], crate::judged::UNKNOWN);
        let json = serde_json::to_value(&truth).unwrap();
        assert_eq!(json["rows"][1]["carried"], true);
        assert!(json["rows"][0].get("carried").is_none());
    }

    #[test]
    fn a_row_carries_each_steps_time_and_a_throttled_run_says_so() {
        let out = tempfile::tempdir().unwrap();
        let mut c = card(RunResult::Failed, Vec::new());
        c.steps = serde_json::from_value(serde_json::json!([
            {"step": "data", "status": "ran", "seconds": 120.5},
            {"step": "g6", "status": "ran", "seconds": 77.0},
            {"step": "deploy", "status": "notRun", "seconds": 0.0}
        ]))
        .unwrap();
        c.artifacts
            .insert("data.scorecard".into(), "data/scorecard.json".into());
        for id in ["a", "b"] {
            util::write_json(&batch::run_dir(out.path(), id).join("scorecard.json"), &c).unwrap();
        }
        let data = |throttled: u64| {
            serde_json::json!({
                "steps": {
                    "stage": {"status": "ran", "seconds": 61.2},
                    "derive": {"status": "skipped", "seconds": 0.1, "reason": "current"},
                    "capture": {"status": "notRun", "seconds": 0.0}
                },
                "throttling": {"throttledQueries": throttled, "throttledRuns": 0, "retryMs": 4500}
            })
        };
        util::write_json(
            &batch::run_dir(out.path(), "a").join("data/scorecard.json"),
            &data(2),
        )
        .unwrap();
        util::write_json(
            &batch::run_dir(out.path(), "b").join("data/scorecard.json"),
            &data(0),
        )
        .unwrap();
        let logs = out.path().join("logs");
        std::fs::create_dir_all(&logs).unwrap();
        std::fs::write(
            logs.join("a.log"),
            "run: data path\nerror: HTTP 429 Too Many Requests\n",
        )
        .unwrap();
        std::fs::write(logs.join("a.capture.log"), "interactive after 3429 ms\n").unwrap();
        std::fs::write(
            logs.join("b.log"),
            "Modules fails: Age module:action:Action5_BC26DD8AAF5E490C8264B9E6742BA429F\n\
             throttled 0 queries\n",
        )
        .unwrap();
        let tool = ToolIdentity {
            version: "0".into(),
            commit: "c".into(),
        };
        let p = build(
            tool,
            "m",
            out.path(),
            &[job("a"), job("b")],
            &[record("a", Some(1)), record("b", Some(1))],
        );
        let (a, b) = (&p.rows[0], &p.rows[1]);
        assert_eq!(
            a.steps,
            BTreeMap::from([
                ("data".to_owned(), 120.5),
                ("data derive".to_owned(), 0.1),
                ("data stage".to_owned(), 61.2),
                ("g6".to_owned(), 77.0),
            ])
        );
        assert_eq!(
            a.throttled,
            [
                "data: 2 queries and 0 Spark runs throttled, 4.5 s of retries",
                "a.log: error: HTTP 429 Too Many Requests"
            ]
        );
        assert!(
            b.throttled.is_empty(),
            "429 inside an id, and a count of none, are not throttling: {:?}",
            b.throttled
        );
        let lines = truth_lines(&p);
        assert!(
            lines
                .iter()
                .any(|l| l.starts_with("  a: ") && l.ends_with(" [throttled]"))
        );
        assert!(
            lines
                .iter()
                .any(|l| l.starts_with("  b: ") && !l.contains("throttled"))
        );
    }

    /// The cards of a run's scorecard.
    const CARDS: [&str; 15] = [
        "G0",
        "G1",
        "G3 (fixture)",
        "G3 (live)",
        "G4a (fixture)",
        "G4a (live)",
        "G4b (fixture)",
        "G4b (live)",
        "G4c (fixture)",
        "G4c (live)",
        "G5",
        "G6",
        "connector",
        "live data",
        "modules",
    ];

    /// `n` fabricated rows in the shape of a portfolio: a long tail of constructs, a few that
    /// block most worksheets, about a third of workbooks failing, some that did not finish.
    fn synthetic(n: usize) -> Vec<Row> {
        let mut seed: u64 = 0x9e37_79b9_7f4a_7c15;
        let mut next = move |m: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            usize::try_from(seed % m as u64).unwrap_or(0)
        };
        let data: Vec<String> = (0..60).map(|i| format!("dataConstruct{i:02}")).collect();
        let drawing: Vec<String> = (0..40).map(|i| format!("markType{i:02}")).collect();
        // Skewed: construct i is picked with weight ~ 1/(i+1).
        fn pick(names: &[String], next: &mut dyn FnMut(usize) -> usize) -> String {
            let i = next(names.len());
            names[next(i + 1)].clone()
        }
        let gates = [
            "G1",
            "G4a (live)",
            "G4a (fixture)",
            "G4b (live)",
            "G5",
            "G6",
        ];
        (0..n)
            .map(|i| {
                let visible = 1 + next(60);
                let blocked = next(visible / 4 + 1);
                let mut blockers = BTreeMap::new();
                for _ in 0..blocked {
                    let key = if next(3) == 0 {
                        format!("drawing {}", pick(&drawing, &mut next))
                    } else {
                        format!("data {}", pick(&data, &mut next))
                    };
                    *blockers.entry(key).or_insert(0) += 1;
                }
                let placeholders: BTreeMap<String, usize> = blockers
                    .iter()
                    .filter_map(|(k, v)| k.strip_prefix("drawing ").map(|c| (c.to_owned(), *v)))
                    .collect();
                let placeholder = placeholders.values().sum::<usize>();
                let unfinished = next(100) == 0;
                let mut failed_checks = BTreeMap::new();
                for _ in 0..next(4) {
                    let entry: &mut [usize; 2] = failed_checks
                        .entry(gates[next(gates.len())].to_owned())
                        .or_default();
                    entry[0] += 1 + next(5);
                }
                let result = if unfinished || blocked > 0 || !failed_checks.is_empty() {
                    RunResult::Failed
                } else if next(10) == 0 {
                    RunResult::PassedWithAcceptedDeviations
                } else {
                    RunResult::Passed
                };
                let failing = (blocked + failed_checks.len()).min(visible);
                let gates: BTreeMap<String, String> = if unfinished {
                    BTreeMap::new()
                } else {
                    CARDS
                        .iter()
                        .map(|gate| {
                            // G4c without a rendered view is the common case of a batch.
                            let outcome = match (gate.starts_with("G4c"), next(10)) {
                                (true, 0..=6) => "notEvaluable",
                                (_, 0) => "fail",
                                (_, 1) => "notRun",
                                _ => "pass",
                            };
                            ((*gate).to_owned(), outcome.to_owned())
                        })
                        .collect()
                };
                Row {
                    id: format!("wb-{i:04}"),
                    workbook: format!("Workbook number {i} with a long-ish name.twbx"),
                    view_url: format!("https://tableau.example/views/W{i}/Overview"),
                    control: false,
                    workspace: None,
                    result,
                    exit: (!unfinished).then_some(match result {
                        RunResult::Passed => 0,
                        RunResult::PassedWithAcceptedDeviations => ACCEPTED_EXIT,
                        RunResult::PassedNotFullyEvaluated | RunResult::NotFullyCompared => {
                            NOT_FULLY_EVALUATED_EXIT
                        }
                        RunResult::Failed => 1,
                    }),
                    error: unfinished
                        .then(|| "the run exited with 101 and left no scorecard".into()),
                    reused: i % 2 == 0,
                    seconds: 120.0 + next(900) as f64,
                    steps: BTreeMap::new(),
                    throttled: Vec::new(),
                    truth: (!unfinished).then(|| Truth {
                        ready: visible,
                        pass: visible - failing,
                        fail: failing,
                        causes: BTreeMap::from([("fail rowCount".to_owned(), failing)]),
                        ..Truth::default()
                    }),
                    captured_at: None,
                    worksheets: if unfinished {
                        Worksheets::default()
                    } else {
                        Worksheets {
                            visible,
                            planned: visible - blocked.min(visible),
                            with_query: visible - blocked.min(visible),
                            drawn: visible - placeholder.min(visible),
                            placeholders: placeholder,
                            passing: visible - failing,
                            accepted: 0,
                            failing,
                            not_evaluated: 0,
                            ..Worksheets::default()
                        }
                    },
                    modules: (!unfinished).then(|| Modules {
                        complete: visible - blocked.min(visible),
                        partial: usize::from(i % 31 == 0),
                    }),
                    placeholders,
                    omissions: BTreeMap::new(),
                    unserved: BTreeMap::new(),
                    migrated: None,
                    blockers,
                    failed_checks,
                    unserved_checks: 0,
                    not_evaluable: gates
                        .iter()
                        .filter(|(g, o)| g.starts_with("G4c") && o.as_str() == "notEvaluable")
                        .map(|(g, _)| (g.clone(), vec!["evidenceAbsent".to_owned()]))
                        .collect(),
                    gates,
                    failures: (0..failing)
                        .map(|j| {
                            format!("worksheet Sheet {j}: its query module has no generated DAX")
                        })
                        .collect(),
                    unevaluated: Vec::new(),
                    items: None,
                    scorecard: (!unfinished).then(|| format!("workbooks/wb-{i:04}/scorecard.json")),
                }
            })
            .collect()
    }

    /// A portfolio of 2,000 workbooks: what it costs to build, how big it is, and that the page
    /// leads with the totals and the work plan and can be filtered by result and by blocker.
    /// `RFM_PORTFOLIO_OUT=<dir>` writes the JSON and the page there to look at.
    #[test]
    fn a_portfolio_of_two_thousand_workbooks_stays_usable() {
        let rows = synthetic(2_000);
        let tool = ToolIdentity {
            version: "0".into(),
            commit: "c".into(),
        };
        let t0 = std::time::Instant::now();
        let p = summarize(tool, "portfolio.toml", rows);
        let summarized = t0.elapsed();
        let page = render(&p);
        let rendered = t0.elapsed() - summarized;
        let json = serde_json::to_string_pretty(&p).unwrap();
        let serialized = t0.elapsed() - summarized - rendered;
        eprintln!(
            "2,000 rows: summarize {summarized:?}, render {rendered:?} ({} KB), JSON {serialized:?} ({} KB); \
             {} constructs in the work plan",
            page.len() / 1024,
            json.len() / 1024,
            p.blockers.len()
        );
        if let Some(dir) = std::env::var_os("RFM_PORTFOLIO_OUT") {
            let dir = PathBuf::from(dir);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("portfolio.json"), &json).unwrap();
            std::fs::write(dir.join("portfolio.html"), &page).unwrap();
        }
        assert_eq!(p.rows.len(), 2_000);
        let at = |s: &str| {
            page.find(s)
                .unwrap_or_else(|| panic!("{s} not on the page"))
        };
        assert!(at("<h2>Worksheets</h2>") < at("Work plan"));
        assert!(at("Work plan") < at("<h2>Workbooks</h2>"));
        // The construct tables are capped; the rest is counted and left to the JSON.
        assert!(p.blockers.len() > ON_PAGE);
        assert!(page.contains(&format!("{} more constructs", p.blockers.len() - ON_PAGE)));
        // Every row carries its result's class, and the top blocker's filter matches as many
        // rows as the work plan says it blocks workbooks.
        assert_eq!(page.matches("<tr class=\"").count(), 2_000);
        assert_eq!(page.matches(" b0").count(), p.blockers[0].workbooks);
        assert!(!page.contains("<script"));
        // The modules are summed over the rows that report them.
        let modules = p.modules.unwrap();
        let partial: usize = p
            .rows
            .iter()
            .filter_map(|r| r.modules.as_ref().map(|m| m.partial))
            .sum();
        assert_eq!(modules.partial, partial);
        assert!(page.contains(&format!(
            "Query modules: {} complete, {} partial.",
            modules.complete, modules.partial
        )));
        // Each gate over the workbooks counts every finished one once, with why it could not
        // judge; the table comes before the workbooks.
        let finished = p.rows.iter().filter(|r| r.scorecard.is_some()).count();
        assert_eq!(p.gates.len(), CARDS.len());
        for g in &p.gates {
            assert_eq!(g.passed + g.failed + g.not_evaluable + g.not_run, finished);
        }
        let g4c = p.gates.iter().find(|g| g.gate == "G4c (live)").unwrap();
        assert!(g4c.not_evaluable > 0);
        assert_eq!(g4c.reasons["evidenceAbsent"], g4c.not_evaluable);
        assert!(at("Gates over the workbooks") < at("<h2>Workbooks</h2>"));
    }
}
