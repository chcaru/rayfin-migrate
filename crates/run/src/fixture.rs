//! The fixture gates of a batch, and how two batches' fixture gates differ.
//!
//! A fixture-only batch (`fleet run --fixture-only`) runs, for each sample, only what needs no
//! Fabric: the app is planned, generated and built from the capture, and judged on Tableau's own
//! rows as fixtures (G6, G2, the modules gate, G4a, G4b, G4c and G3 on fixtures). That is enough
//! to see a change in how marks are drawn before any batch on Fabric. [`compare`] reads two such
//! batches and says, per sample, which fixture gates changed outcome and which failed checks were
//! gained and lost; [`Comparison::worse`] is the count a change must not raise.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::Path;

use rfm_ir::gates::{
    DataMode, FailedCheck, FixturePlan, GateCard, GateId, GateOutcome, RunScorecard, StepStatus,
};
use serde::Serialize;

use crate::Error;
use crate::batch::run_dir;
use crate::drawn::Charts;

/// The gates a fixture-only run evaluates, in the order they are reported.
pub const FIXTURE_GATES: [(GateId, Option<DataMode>); 7] = [
    (GateId::G6, None),
    (GateId::G2, None),
    (GateId::Modules, None),
    (GateId::G4a, Some(DataMode::Fixture)),
    (GateId::G4b, Some(DataMode::Fixture)),
    (GateId::G4c, Some(DataMode::Fixture)),
    (GateId::G3, Some(DataMode::Fixture)),
];

/// What a batch summary of fixture gates says first, so that nobody reads it as a verdict.
pub const NOT_A_VERDICT: &str = "fixture-only batch: G0, G1 (the value gate), the domains and \
    every live gate were not run, so no sample is judged passed; these are the fixture gates only";

/// The comparison's Markdown, written in the new batch's directory.
pub const COMPARISON: &str = "fixture-comparison.md";

/// A gate's outcome as a word: `pass`, `fail`, `notEvaluable`, or `not run`.
#[must_use]
pub fn outcome_word(outcome: Option<GateOutcome>) -> &'static str {
    outcome.map_or("not run", GateOutcome::as_str)
}

/// How good an outcome is, to tell worse from better: a pass, then not evaluable, then not run,
/// then a failure.
const fn rank(outcome: Option<GateOutcome>) -> u8 {
    match outcome {
        Some(GateOutcome::Pass) => 3,
        Some(GateOutcome::NotEvaluable) => 2,
        None => 1,
        Some(GateOutcome::Fail) => 0,
    }
}

/// A gate's short name with its mode: `g4a/fixture`, `modules`.
#[must_use]
pub fn gate_name(gate: GateId, mode: Option<DataMode>) -> String {
    let name = serde_json::to_value(gate)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default();
    match mode {
        Some(mode) => format!("{name}/{}", mode.as_str()),
        None => name,
    }
}

fn is_fixture(gate: GateId, mode: Option<DataMode>) -> bool {
    FIXTURE_GATES.contains(&(gate, mode))
}

fn card(card: &RunScorecard, gate: GateId, mode: Option<DataMode>) -> Option<&GateCard> {
    card.gates.iter().find(|g| g.gate == gate && g.mode == mode)
}

/// A failed check of a fixture gate as one line: `g4a/fixture <subject> :: <check>`, an accepted
/// one marked.
fn check_line(c: &FailedCheck) -> String {
    format!(
        "{} {} :: {}{}",
        gate_name(c.gate, c.mode),
        c.subject,
        c.check,
        if c.accepted.is_some() {
            " (accepted)"
        } else {
            ""
        }
    )
}

fn fixture_checks(card: &RunScorecard) -> BTreeSet<String> {
    card.failed_checks
        .iter()
        .filter(|c| is_fixture(c.gate, c.mode))
        .map(check_line)
        .collect()
}

/// What a run's data was planned on, in words: [`SYNTHETIC`] for a fixture-only run without
/// `--statistics` (also one whose scorecard was written before the basis was recorded),
/// [`STAGED_COPY`] for one with it and for a run on Fabric (the data path plans on its staged
/// copy), or [`NOT_PLANNED`] when a fixture-only run's data step failed (a staged copy refused).
#[must_use]
pub fn basis(card: &RunScorecard) -> &'static str {
    match &card.fixture_plan {
        _ if !card.fixture_only => STAGED_COPY,
        Some(FixturePlan::StagedCopy { .. }) => STAGED_COPY,
        Some(FixturePlan::Synthetic) => SYNTHETIC,
        None if card
            .steps
            .iter()
            .any(|s| s.step == "data" && s.status == StepStatus::Failed) =>
        {
            NOT_PLANNED
        }
        None => SYNTHETIC,
    }
}

/// [`basis`]: planned on synthetic names, without statistics.
pub const SYNTHETIC: &str = "synthetic names without statistics";
/// [`basis`]: planned on the staged copy's names and statistics (`--statistics`).
pub const STAGED_COPY: &str = "the staged copy's names and statistics";
/// [`basis`]: the data step failed, so nothing was planned.
pub const NOT_PLANNED: &str = "not planned (the data step failed)";

/// One fixture gate whose outcome differs between the two batches.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GateChange {
    /// The gate and mode, `g4a/fixture`.
    pub gate: String,
    /// The outcome in the base batch.
    pub base: String,
    /// The outcome in the new batch.
    pub new: String,
    /// Whether the new outcome is worse.
    pub worse: bool,
}

/// How a sample stands in the comparison.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum SampleStatus {
    /// Both batches judged it; [`SampleChange::gates`] and the checks say what differs.
    Compared,
    /// A run of it did not finish, or wrote no scorecard, in one of the batches: not compared.
    NotCompared,
    /// Only in the base batch.
    OnlyBase,
    /// Only in the new batch.
    OnlyNew,
}

/// One sample's differences.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SampleChange {
    /// The workbook id.
    pub id: String,
    /// How it stands.
    pub status: SampleStatus,
    /// Why it was not compared.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// The fixture gates whose outcome changed.
    pub gates: Vec<GateChange>,
    /// Failed checks of the fixture gates in the new batch and not in the base.
    pub gained: Vec<String>,
    /// Failed checks of the fixture gates in the base batch and not in the new.
    pub lost: Vec<String>,
    /// What its data was planned on in the base batch and in the new ([`basis`]), when they
    /// differ: a gate or check may then differ for that alone.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub planned_on: Option<[String; 2]>,
}

/// Two batches' fixture gates compared.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Comparison {
    /// The base batch's directory.
    pub base: String,
    /// The new batch's directory.
    pub new: String,
    /// Every sample in either batch, by id.
    pub samples: Vec<SampleChange>,
    /// Samples compared.
    pub compared: usize,
    /// Gate outcomes that got worse.
    pub worse: usize,
    /// Gate outcomes that got better.
    pub better: usize,
    /// Failed checks gained.
    pub gained: usize,
    /// Failed checks lost.
    pub lost: usize,
    /// Samples not compared (a run that did not finish, no scorecard, or in one batch only).
    pub not_compared: usize,
    /// Samples compared whose data was planned on another basis in each batch.
    pub other_basis: usize,
}

impl Comparison {
    /// The summary line.
    #[must_use]
    pub fn summary(&self) -> String {
        let mut line = format!(
            "fixture gates: {} samples compared, {} worse, {} better; checks gained {}, lost {}; \
             {} not compared",
            self.compared, self.worse, self.better, self.gained, self.lost, self.not_compared
        );
        if self.other_basis > 0 {
            let _ = write!(
                line,
                "; {} planned on another basis in each batch",
                self.other_basis
            );
        }
        line
    }

    /// The comparison as Markdown: one section per sample with a difference, then the summary.
    #[must_use]
    pub fn markdown(&self) -> String {
        let mut out = format!(
            "Fixture gates of `{}` against `{}`.\n\n",
            self.new, self.base
        );
        let mut quiet = 0;
        for s in &self.samples {
            let unchanged = s.status == SampleStatus::Compared
                && s.gates.is_empty()
                && s.gained.is_empty()
                && s.lost.is_empty()
                && s.planned_on.is_none();
            if unchanged {
                quiet += 1;
                continue;
            }
            let _ = writeln!(out, "### {}\n", s.id);
            if let Some([base, new]) = &s.planned_on {
                let _ = writeln!(
                    out,
                    "Planned on {base} in the base batch and on {new} in the new: a gate or \
                     check may differ for that alone.\n"
                );
            }
            match s.status {
                SampleStatus::Compared => {}
                SampleStatus::NotCompared => {
                    let _ = writeln!(
                        out,
                        "Not compared: {}.\n",
                        s.reason.as_deref().unwrap_or("no scorecard")
                    );
                }
                SampleStatus::OnlyBase => out.push_str("Only in the base batch.\n\n"),
                SampleStatus::OnlyNew => out.push_str("Only in the new batch.\n\n"),
            }
            if !s.gates.is_empty() {
                out.push_str("| Gate | Base | New | |\n|---|---|---|---|\n");
                for g in &s.gates {
                    let _ = writeln!(
                        out,
                        "| {} | {} | {} | {} |",
                        g.gate,
                        g.base,
                        g.new,
                        if g.worse { "worse" } else { "better" }
                    );
                }
                out.push('\n');
            }
            if !s.gained.is_empty() || !s.lost.is_empty() {
                out.push_str("```\n");
                for c in &s.gained {
                    let _ = writeln!(out, "+ {c}");
                }
                for c in &s.lost {
                    let _ = writeln!(out, "- {c}");
                }
                out.push_str("```\n\n");
            }
        }
        let _ = writeln!(
            out,
            "{} samples, {quiet} of them with every fixture gate and check unchanged.",
            self.samples.len()
        );
        let _ = writeln!(out, "{}", self.summary());
        out
    }
}

/// A sample's scorecard in a batch, or why there is none to read.
fn scorecard(dir: &Path, id: &str) -> Result<RunScorecard, String> {
    let run = run_dir(dir, id);
    if let Some(reason) = crate::unfinished(&run) {
        return Err(reason);
    }
    let path = run.join("scorecard.json");
    if !path.is_file() {
        return Err("no scorecard".to_owned());
    }
    crate::util::read_json(&path).map_err(|e| e.to_string())
}

fn ids(dir: &Path) -> Result<BTreeSet<String>, Error> {
    let workbooks = dir.join("workbooks");
    let mut ids = BTreeSet::new();
    if !workbooks.is_dir() {
        return Ok(ids);
    }
    for entry in std::fs::read_dir(&workbooks).map_err(Error::io("read", &workbooks))? {
        let entry = entry.map_err(Error::io("read", &workbooks))?;
        if entry.path().is_dir() {
            ids.insert(entry.file_name().to_string_lossy().into_owned());
        }
    }
    Ok(ids)
}

/// Compares the fixture gates of the batch in `new` with those of the batch in `base` (each a
/// `fleet run` output directory). A run that did not finish is never compared.
///
/// # Errors
///
/// When a batch directory cannot be listed.
pub fn compare(base: &Path, new: &Path) -> Result<Comparison, Error> {
    let (in_base, in_new) = (ids(base)?, ids(new)?);
    let mut samples = Vec::new();
    for id in in_base.union(&in_new) {
        let mut sample = SampleChange {
            id: id.clone(),
            status: SampleStatus::Compared,
            reason: None,
            gates: Vec::new(),
            gained: Vec::new(),
            lost: Vec::new(),
            planned_on: None,
        };
        if !in_new.contains(id) {
            sample.status = SampleStatus::OnlyBase;
        } else if !in_base.contains(id) {
            sample.status = SampleStatus::OnlyNew;
        } else {
            match (scorecard(base, id), scorecard(new, id)) {
                (Ok(a), Ok(b)) => differ(&mut sample, &a, &b),
                (Err(why), _) => {
                    sample.status = SampleStatus::NotCompared;
                    sample.reason = Some(format!("in the base batch, {why}"));
                }
                (_, Err(why)) => {
                    sample.status = SampleStatus::NotCompared;
                    sample.reason = Some(format!("in the new batch, {why}"));
                }
            }
        }
        samples.push(sample);
    }
    let compared: Vec<&SampleChange> = samples
        .iter()
        .filter(|s| s.status == SampleStatus::Compared)
        .collect();
    let worse = compared
        .iter()
        .map(|s| s.gates.iter().filter(|g| g.worse).count())
        .sum();
    let better = compared
        .iter()
        .map(|s| s.gates.iter().filter(|g| !g.worse).count())
        .sum();
    let gained = compared.iter().map(|s| s.gained.len()).sum();
    let lost = compared.iter().map(|s| s.lost.len()).sum();
    let other_basis = compared.iter().filter(|s| s.planned_on.is_some()).count();
    let compared_count = compared.len();
    Ok(Comparison {
        base: base.display().to_string(),
        new: new.display().to_string(),
        not_compared: samples.len() - compared_count,
        compared: compared_count,
        samples,
        worse,
        better,
        gained,
        lost,
        other_basis,
    })
}

fn differ(sample: &mut SampleChange, a: &RunScorecard, b: &RunScorecard) {
    let (x, y) = (basis(a), basis(b));
    if x != y {
        sample.planned_on = Some([x.to_owned(), y.to_owned()]);
    }
    for (gate, mode) in FIXTURE_GATES {
        let x = card(a, gate, mode).and_then(|c| c.outcome);
        let y = card(b, gate, mode).and_then(|c| c.outcome);
        if x != y {
            sample.gates.push(GateChange {
                gate: gate_name(gate, mode),
                base: outcome_word(x).to_owned(),
                new: outcome_word(y).to_owned(),
                worse: rank(y) < rank(x),
            });
        }
    }
    let (x, y) = (fixture_checks(a), fixture_checks(b));
    sample.gained = y.difference(&x).cloned().collect();
    sample.lost = x.difference(&y).cloned().collect();
}

/// The fixture gates' outcomes over a batch's samples: per gate, the count of each outcome, and
/// the samples that did not finish (counted apart, never judged).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Tally {
    /// Per gate (`g4a/fixture`), the count of each outcome word.
    pub gates: BTreeMap<String, BTreeMap<String, usize>>,
    /// The charts those gates judged, with a query and from captured rows alone.
    pub charts: Charts,
    /// Samples whose run finished.
    pub finished: usize,
    /// Samples whose run finished, by what their data was planned on ([`basis`]).
    pub planned_on: BTreeMap<String, usize>,
    /// Samples whose run did not finish or wrote no scorecard, with the reason.
    pub unfinished: Vec<(String, String)>,
}

impl Tally {
    /// One line per fixture gate, then one per kind of chart, then one per sample that did not
    /// finish.
    #[must_use]
    pub fn lines(&self) -> Vec<String> {
        let mut lines = vec![NOT_A_VERDICT.to_owned()];
        if !self.planned_on.is_empty() {
            let bases: Vec<String> = self
                .planned_on
                .iter()
                .map(|(basis, n)| format!("{n} on {basis}"))
                .collect();
            lines.push(format!("  data planned on: {}", bases.join(", ")));
        }
        for (gate, mode) in FIXTURE_GATES {
            let name = gate_name(gate, mode);
            let counts = self.gates.get(&name).cloned().unwrap_or_default();
            let words: Vec<String> = ["pass", "fail", "notEvaluable", "not run"]
                .iter()
                .filter_map(|w| counts.get(*w).map(|n| format!("{w} {n}")))
                .collect();
            lines.push(format!(
                "  {name}: {}",
                if words.is_empty() {
                    "no sample".to_owned()
                } else {
                    words.join(", ")
                }
            ));
        }
        lines.extend(self.charts.lines().iter().map(|l| format!("  {l}")));
        for (id, why) in &self.unfinished {
            lines.push(format!("  {id}: did not finish: {why}"));
        }
        lines
    }
}

/// The fixture gates' outcomes over the batch in `dir`.
///
/// # Errors
///
/// When the batch directory cannot be listed.
pub fn tally(dir: &Path) -> Result<Tally, Error> {
    let mut t = Tally::default();
    for id in ids(dir)? {
        match scorecard(dir, &id) {
            Ok(card) => {
                t.finished += 1;
                *t.planned_on.entry(basis(&card).to_owned()).or_default() += 1;
                t.charts.add(&card);
                for (gate, mode) in FIXTURE_GATES {
                    let word = outcome_word(self::card(&card, gate, mode).and_then(|c| c.outcome));
                    *t.gates
                        .entry(gate_name(gate, mode))
                        .or_default()
                        .entry(word.to_owned())
                        .or_default() += 1;
                }
            }
            Err(why) => t.unfinished.push((id, why)),
        }
    }
    Ok(t)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use serde_json::{Value, json};

    use super::{SampleStatus, compare, tally};

    /// Writes a scorecard for `id` into the batch at `dir`: `gates` are (gate, mode, outcome),
    /// `checks` (gate, mode, subject, check). Fields the comparison does not read are copied from
    /// the scorecard's minimal valid form.
    fn sample(
        dir: &Path,
        id: &str,
        gates: &[(&str, Option<&str>, Option<&str>)],
        checks: &[(&str, Option<&str>, &str, &str)],
    ) {
        let run = dir.join("workbooks").join(id);
        std::fs::create_dir_all(&run).unwrap();
        let gates: Vec<Value> = gates
            .iter()
            .map(|(gate, mode, outcome)| json!({"gate": gate, "mode": mode, "outcome": outcome}))
            .collect();
        let checks: Vec<Value> = checks
            .iter()
            .map(|(gate, mode, subject, check)| {
                json!({"gate": gate, "mode": mode, "subject": subject, "check": check,
                       "message": "m"})
            })
            .collect();
        let card = json!({
            "version": 5,
            "tool": {"version": "0", "commit": "c"},
            "workbook": {"file": format!("{id}.twbx"), "sha256": "s", "viewUrl": "u"},
            "passed": false,
            "result": "failed",
            "fixtureOnly": true,
            "failures": ["fixture-only run"],
            "failedChecks": checks,
            "tokens": 0,
            "gates": gates,
            "dashboards": [], "worksheets": [], "steps": [],
            "placeholders": {}, "diagnostics": {}, "artifacts": {},
        });
        // It must read as a scorecard, or every test here would compare nothing.
        serde_json::from_value::<rfm_ir::gates::RunScorecard>(card.clone()).unwrap();
        std::fs::write(
            run.join("scorecard.json"),
            serde_json::to_vec_pretty(&card).unwrap(),
        )
        .unwrap();
    }

    const PASSING: &[(&str, Option<&str>, Option<&str>)] = &[
        ("g6", None, Some("pass")),
        ("g4a", Some("fixture"), Some("pass")),
        ("g4b", Some("fixture"), Some("pass")),
    ];

    #[test]
    fn a_gate_that_fails_now_is_worse_and_its_checks_are_gained() {
        let (base, new) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        sample(base.path(), "a", PASSING, &[]);
        sample(
            new.path(),
            "a",
            &[
                ("g6", None, Some("pass")),
                ("g4a", Some("fixture"), Some("fail")),
                ("g4b", Some("fixture"), Some("pass")),
            ],
            &[
                ("g4a", Some("fixture"), "Sheet 1", "data"),
                // A live gate's check is not a fixture gate's: left out.
                ("g4a", Some("live"), "Sheet 1", "data"),
            ],
        );
        let c = compare(base.path(), new.path()).unwrap();
        assert_eq!((c.compared, c.worse, c.better), (1, 1, 0));
        let s = &c.samples[0];
        assert_eq!(s.gates.len(), 1);
        assert_eq!(
            (
                s.gates[0].gate.as_str(),
                s.gates[0].base.as_str(),
                s.gates[0].new.as_str()
            ),
            ("g4a/fixture", "pass", "fail")
        );
        assert!(s.gates[0].worse);
        assert_eq!(s.gained, ["g4a/fixture Sheet 1 :: data"]);
        assert!(s.lost.is_empty());
        let md = c.markdown();
        assert!(md.contains("+ g4a/fixture Sheet 1 :: data"), "{md}");
        assert!(md.contains("| g4a/fixture | pass | fail | worse |"), "{md}");
        assert!(
            md.ends_with(
                "fixture gates: 1 samples compared, 1 worse, 0 better; checks gained 1, \
                 lost 0; 0 not compared\n"
            ),
            "{md}"
        );
    }

    #[test]
    fn a_fix_is_better_and_identical_batches_differ_in_nothing() {
        let (base, new) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let failing = [
            ("g6", None, Some("pass")),
            ("g4a", Some("fixture"), Some("fail")),
            ("g4b", Some("fixture"), Some("pass")),
        ];
        let check = [("g4a", Some("fixture"), "Sheet 1", "labelText")];
        sample(base.path(), "a", &failing, &check);
        sample(new.path(), "a", PASSING, &[]);
        sample(base.path(), "b", PASSING, &[]);
        sample(new.path(), "b", PASSING, &[]);
        let c = compare(base.path(), new.path()).unwrap();
        assert_eq!((c.compared, c.worse, c.better, c.lost), (2, 0, 1, 1));
        assert_eq!(c.samples[0].lost, ["g4a/fixture Sheet 1 :: labelText"]);
        assert!(c.samples[1].gates.is_empty() && c.samples[1].gained.is_empty());

        let same = compare(base.path(), base.path()).unwrap();
        assert_eq!(
            (same.worse, same.better, same.gained, same.lost),
            (0, 0, 0, 0)
        );
    }

    #[test]
    fn pass_to_not_evaluable_and_not_run_to_fail_are_worse() {
        let (base, new) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        sample(
            base.path(),
            "a",
            &[
                ("g4c", Some("fixture"), Some("pass")),
                ("g3", Some("fixture"), None),
            ],
            &[],
        );
        sample(
            new.path(),
            "a",
            &[
                ("g4c", Some("fixture"), Some("notEvaluable")),
                ("g3", Some("fixture"), Some("fail")),
            ],
            &[],
        );
        let c = compare(base.path(), new.path()).unwrap();
        assert_eq!(c.worse, 2);
        assert_eq!(c.samples[0].gates[1].base, "not run");
    }

    #[test]
    fn a_run_that_did_not_finish_is_not_compared_and_not_tallied() {
        let (base, new) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        sample(base.path(), "a", PASSING, &[]);
        sample(new.path(), "a", PASSING, &[]);
        std::fs::write(new.path().join("workbooks/a/run.unfinished"), "x").unwrap();
        sample(new.path(), "b", PASSING, &[]);
        let c = compare(base.path(), new.path()).unwrap();
        assert_eq!((c.compared, c.not_compared, c.worse), (0, 2, 0));
        assert_eq!(c.samples[0].status, SampleStatus::NotCompared);
        assert!(
            c.samples[0]
                .reason
                .as_deref()
                .unwrap()
                .starts_with("in the new batch, this run did not finish")
        );
        assert_eq!(c.samples[1].status, SampleStatus::OnlyNew);

        let t = tally(new.path()).unwrap();
        assert_eq!(t.finished, 1);
        assert_eq!(t.unfinished.len(), 1);
        assert_eq!(t.gates["g4a/fixture"]["pass"], 1);
        let lines = t.lines();
        assert!(lines[0].contains("no sample is judged passed"));
        assert!(lines.iter().any(|l| l == "  g4a/fixture: pass 1"));
        assert!(lines.iter().any(|l| l.starts_with("  a: did not finish")));
    }

    /// Sets `key` in the scorecard of `id` in the batch at `dir`.
    fn patch(dir: &Path, id: &str, key: &str, value: &Value) {
        let path = dir.join("workbooks").join(id).join("scorecard.json");
        let mut card: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        card[key] = value.clone();
        serde_json::from_value::<rfm_ir::gates::RunScorecard>(card.clone()).unwrap();
        std::fs::write(&path, serde_json::to_vec_pretty(&card).unwrap()).unwrap();
    }

    fn planned_on(dir: &Path, id: &str, plan: &Value) {
        patch(dir, id, "fixturePlan", plan);
    }

    #[test]
    fn a_sample_planned_on_another_basis_in_each_batch_is_named() {
        let (base, new) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        // The base batch was written before the basis was recorded: synthetic names.
        sample(base.path(), "a", PASSING, &[]);
        sample(new.path(), "a", PASSING, &[]);
        let copy = json!({"basis": "stagedCopy", "stagingRun": "r1",
                          "statisticsProgram": "0123456789ab"});
        planned_on(new.path(), "a", &copy);
        sample(base.path(), "b", PASSING, &[]);
        sample(new.path(), "b", PASSING, &[]);
        planned_on(new.path(), "b", &json!({"basis": "synthetic"}));
        // A run on Fabric planned on its staged copy too.
        sample(base.path(), "c", PASSING, &[]);
        patch(base.path(), "c", "fixtureOnly", &json!(false));
        sample(new.path(), "c", PASSING, &[]);
        planned_on(new.path(), "c", &copy);

        let c = compare(base.path(), new.path()).unwrap();
        assert_eq!((c.compared, c.worse, c.other_basis), (3, 0, 1));
        assert_eq!(
            c.samples[0].planned_on,
            Some([super::SYNTHETIC.to_owned(), super::STAGED_COPY.to_owned()])
        );
        assert_eq!(c.samples[1].planned_on, None);
        assert_eq!(c.samples[2].planned_on, None);
        assert!(
            c.summary()
                .ends_with("; 0 not compared; 1 planned on another basis in each batch"),
            "{}",
            c.summary()
        );
        let md = c.markdown();
        assert!(
            md.contains(
                "Planned on synthetic names without statistics in the base batch and on the \
                 staged copy's names and statistics in the new"
            ),
            "{md}"
        );

        let lines = tally(new.path()).unwrap().lines();
        assert!(
            lines.contains(
                &"  data planned on: 1 on synthetic names without statistics, 2 on the staged \
                  copy's names and statistics"
                    .to_owned()
            ),
            "{lines:?}"
        );
    }

    /// A drawn worksheet of a scorecard: `dax` says whether the app's query for it is written, `zone`
    /// is its place on a page.
    fn chart(name: &str, layer: &str, dax: bool, g4a: &str, zone: &str) -> Value {
        json!({"worksheet": name, "planned": dax, "dax": dax, "component": name, "layer": layer,
               "g4aFixture": g4a,
               "tooltips": {"status": "agreeing", "compared": 1, "agreeing": 1, "differing": 0,
                            "hovered": 1, "zones": [zone]}})
    }

    fn chart_lines(dir: &Path) -> Vec<String> {
        let mut lines = tally(dir).unwrap().lines();
        let gate = lines.iter().rposition(|l| l.starts_with("  g")).unwrap();
        lines.split_off(gate + 1)
    }

    #[test]
    fn charts_from_captured_rows_alone_are_counted_apart_over_the_batch() {
        let dir = tempfile::tempdir().unwrap();
        let fixture = Some("fixture");
        sample(
            dir.path(),
            "a",
            PASSING,
            &[
                ("g4a", fixture, "Levels", "labelText"),
                ("g4b", fixture, "Page/levels", "zoneRect"),
                ("g4c", fixture, "Page/levels", "markColours"),
                ("g4c", fixture, "Page/levels", "guideColours"),
                ("g4c", fixture, "Second/levels", "axes"),
                ("g4c", Some("live"), "Page/levels", "text"),
                // In the places of other charts and of a placeholder, and no picture check.
                ("g4a", fixture, "Levels of sales", "labelText"),
                ("g4c", fixture, "Page/sales", "axes"),
                ("g4b", fixture, "Page/map", "placeholder"),
                ("modules", None, "Levels", "module:text"),
            ],
        );
        let mut levels = chart("Levels", "grammar", false, "fail", "Page/levels");
        // The plan holds a module, and the app's query was still not written.
        levels["module"] = json!("partial");
        levels["tooltips"]["zones"] = json!(["Page/levels", "Second/levels"]);
        let worksheets = json!([
            chart("Sales", "grammar", true, "pass", "Page/sales"),
            levels,
            chart("Map", "placeholder", false, "notEvaluable", "Page/map"),
            // Planned, and not in the app.
            {"worksheet": "Elsewhere", "planned": true, "dax": true},
        ]);
        patch(dir.path(), "a", "worksheets", &worksheets);
        sample(dir.path(), "b", PASSING, &[]);
        let worksheets = json!([
            chart("Detail", "composite", true, "notEvaluable", "Page/detail"),
            chart("Totals", "composite", false, "pass", "Page/totals"),
        ]);
        patch(dir.path(), "b", "worksheets", &worksheets);
        // An accepted deviation is still a failed check.
        let checks = json!([{"gate": "g4a", "mode": "fixture", "subject": "Totals", "check": "axes",
                             "message": "m", "accepted": {"reason": "r", "acceptedBy": "p"}}]);
        patch(dir.path(), "b", "failedChecks", &checks);
        assert_eq!(
            chart_lines(dir.path()),
            [
                "  charts with a query: 2 (G4a on fixtures: pass 1, notEvaluable 1)",
                "  charts from captured rows alone: 2 (G4a on fixtures: pass 1, fail 1); failed \
                 checks in their places: g4a/fixture 2, g4b/fixture 1, g4c/fixture 3, g4c/live 1; \
                 the finished app shows a notice in place of each",
            ]
        );
    }

    #[test]
    fn a_chart_whose_record_does_not_say_is_of_neither_kind() {
        let dir = tempfile::tempdir().unwrap();
        sample(dir.path(), "a", PASSING, &[]);
        let mut worksheets = json!([
            chart("A", "grammar", true, "pass", "Page/a"),
            chart("B", "grammar", false, "pass", "Page/b"),
            chart("C", "grammar", true, "pass", "Page/c"),
            chart("D", "grammar", false, "pass", "Page/d"),
        ]);
        // No layer: G6 did not read the app. No tooltips: no record of the chart's places.
        for n in 0..2_usize {
            worksheets[n].as_object_mut().unwrap().remove("layer");
            worksheets[n + 2]
                .as_object_mut()
                .unwrap()
                .remove("tooltips");
        }
        // Judged on live data alone.
        worksheets[3]["g4aLive"] = worksheets[3]["g4aFixture"].take();
        patch(dir.path(), "a", "worksheets", &worksheets);
        assert_eq!(
            chart_lines(dir.path()),
            [
                "  charts with a query: 0",
                "  charts from captured rows alone: 0",
                "  charts of a kind not said: 4 (G4a on fixtures: pass 3, not run 1)",
            ]
        );
    }
}
