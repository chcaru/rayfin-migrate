//! The record of a run's steps, and the keys that let a step be skipped when its inputs have not
//! changed since the last run into the same output directory.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

use rfm_ir::gates::{CarriedStep, PageTime, StepScore, StepStatus};

use crate::{Error, util};

/// What a step did, when it completed.
pub enum Done {
    /// It ran.
    Ran,
    /// Its inputs had not changed; the earlier result stands.
    Skipped,
}

/// The steps of a run, in order, and their keys under `<out>/state/`.
pub struct Steps {
    state: PathBuf,
    force: bool,
    list: Vec<StepScore>,
    scrub: Vec<(String, String)>,
    /// The steps whose key was carried from an earlier run, until they finish.
    carried: BTreeMap<String, CarriedStep>,
    /// Why a step asked to be carried from an earlier run was not, until it finishes.
    missed: BTreeMap<String, String>,
}

impl Steps {
    /// A new record for a run into `out`. With `force`, no key ever matches.
    pub fn new(out: &Path, force: bool, scrub: Vec<(String, String)>) -> Self {
        Self {
            state: out.join("state"),
            force,
            list: Vec::new(),
            scrub,
            carried: BTreeMap::new(),
            missed: BTreeMap::new(),
        }
    }

    /// Whether `key` is the key the step settled with last time.
    pub fn fresh(&self, step: &str, key: &str) -> bool {
        !self.force
            && std::fs::read_to_string(self.key_path(step)).is_ok_and(|old| old.trim() == key)
    }

    /// The step's recorded result, when `key` is the key it last settled with and `load` reads
    /// the result back. Otherwise `None`, and the step's key is removed before the step runs: a
    /// step that then fails, or stops part-way, leaves no key behind, whatever its inputs are
    /// next time.
    ///
    /// # Errors
    ///
    /// When a stale key cannot be removed.
    pub fn reuse<T>(
        &self,
        step: &str,
        key: &str,
        load: impl FnOnce() -> Option<T>,
    ) -> Result<Option<T>, Error> {
        if self.fresh(step, key)
            && let Some(result) = load()
        {
            return Ok(Some(result));
        }
        self.forget(step)?;
        Ok(None)
    }

    /// Ends a step that ran: records `key` when its result is settled, that is, one a later run
    /// may carry forward instead of running the step again (it passed, or what keeps it from
    /// passing lies in its inputs); otherwise removes the key, so that the step runs next time.
    ///
    /// # Errors
    ///
    /// When the key cannot be written or removed.
    pub fn settle(&self, step: &str, key: &str, settled: bool) -> Result<(), Error> {
        if settled {
            util::write(&self.key_path(step), format!("{key}\n"))
        } else {
            self.forget(step)
        }
    }

    /// Forgets the step's key, so that it runs next time.
    pub fn forget(&self, step: &str) -> Result<(), Error> {
        util::remove_file(&self.key_path(step))
    }

    /// Settles `step` with `key` taken from an earlier run (`run --carry-from`), whose result the
    /// caller has copied in: the step's [`Self::reuse`] then finds it, and when the step ends
    /// skipped it is recorded as carried from `carried`. A step that runs after all (its result
    /// could not be read back) is recorded as ran, not carried.
    ///
    /// # Errors
    ///
    /// When the key cannot be written.
    pub fn carry(&mut self, step: &str, key: &str, carried: CarriedStep) -> Result<(), Error> {
        self.settle(step, key, true)?;
        self.carried.insert(step.to_owned(), carried);
        Ok(())
    }

    /// Records why `step` could not be carried from an earlier run (`run --carry-from`): when the
    /// step then runs, the reason is its detail, so that the scorecard says why it ran.
    pub fn missed(&mut self, step: &str, why: &str) {
        self.missed.insert(step.to_owned(), why.to_owned());
    }

    fn key_path(&self, step: &str) -> PathBuf {
        self.state.join(format!("{step}.key"))
    }

    /// Records the end of a step started at `started`: ran or skipped on `Ok`, failed on `Err`,
    /// which is passed on.
    pub fn finish(
        &mut self,
        step: &str,
        started: Instant,
        result: Result<Done, Error>,
    ) -> Result<(), Error> {
        let carried = self.carried.remove(step);
        let missed = self.missed.remove(step);
        match result {
            Ok(Done::Ran) => {
                self.push(
                    step,
                    StepStatus::Ran,
                    util::seconds(started),
                    missed.as_deref(),
                );
                Ok(())
            }
            Ok(Done::Skipped) => match carried {
                Some(carried) => {
                    let detail = format!(
                        "carried from the earlier run {}: the step settled there with this run's \
                         key (the same generated app, kit, packages, evaluator and inputs) on \
                         the same installed dependencies; its result is used",
                        carried.from
                    );
                    self.push(
                        step,
                        StepStatus::Skipped,
                        util::seconds(started),
                        Some(&detail),
                    );
                    if let Some(score) = self.list.last_mut() {
                        score.carried = Some(CarriedStep {
                            from: scrub(&carried.from, &self.scrub),
                            ..carried
                        });
                    }
                    Ok(())
                }
                None => {
                    self.push(
                        step,
                        StepStatus::Skipped,
                        util::seconds(started),
                        Some("inputs unchanged since the last run; its earlier result is used"),
                    );
                    Ok(())
                }
            },
            Err(error) => {
                let message = error.to_string();
                self.push(
                    step,
                    StepStatus::Failed,
                    util::seconds(started),
                    Some(&message),
                );
                Err(error)
            }
        }
    }

    /// Records a step with a given status.
    pub fn push(&mut self, step: &str, status: StepStatus, seconds: f64, detail: Option<&str>) {
        self.list.push(StepScore {
            step: step.to_owned(),
            status,
            seconds,
            detail: detail.map(|d| self.clean(d)),
            pages: Vec::new(),
            carried: None,
        });
    }

    /// Records where the recorded step `step` spent its time rendering, page by page.
    pub fn pages(&mut self, step: &str, pages: Vec<PageTime>) {
        if let Some(score) = self.list.iter_mut().rev().find(|s| s.step == step) {
            score.pages = pages;
        }
    }

    /// Records a step that did not run, unless it is already recorded.
    pub fn not_run(&mut self, step: &str, why: &str) {
        if !self.recorded(step) {
            self.push(step, StepStatus::NotRun, 0.0, Some(why));
        }
    }

    /// Appends `note` to the detail of the recorded step `step`.
    pub fn note(&mut self, step: &str, note: &str) {
        let note = self.clean(note);
        if let Some(score) = self.list.iter_mut().rev().find(|s| s.step == step) {
            score.detail = Some(match score.detail.take() {
                Some(detail) => format!("{detail}; {note}"),
                None => note,
            });
        }
    }

    /// Whether the step is recorded.
    pub fn recorded(&self, step: &str) -> bool {
        self.list.iter().any(|s| s.step == step)
    }

    /// Whether the step is recorded as ran or skipped.
    pub fn completed(&self, step: &str) -> bool {
        self.list
            .iter()
            .any(|s| s.step == step && matches!(s.status, StepStatus::Ran | StepStatus::Skipped))
    }

    /// The recorded steps.
    pub fn list(&self) -> &[StepScore] {
        &self.list
    }

    /// Adds a value to remove from every text the run writes.
    pub fn scrub_also(&mut self, from: &str, to: &str) {
        self.scrub.push((from.to_owned(), to.to_owned()));
    }

    /// Text without the local paths and identifiers this run knows of.
    pub fn clean(&self, text: &str) -> String {
        scrub(text, &self.scrub)
    }
}

/// Replaces each `(from, to)` in `text`, longest first, trying both slash directions of paths.
pub fn scrub(text: &str, pairs: &[(String, String)]) -> String {
    let mut pairs: Vec<&(String, String)> = pairs.iter().filter(|(f, _)| !f.is_empty()).collect();
    pairs.sort_by_key(|(from, _)| std::cmp::Reverse(from.len()));
    let mut out = text.to_owned();
    for (from, to) in pairs {
        out = out.replace(from.as_str(), to);
        let other = from.replace('\\', "/");
        if &other != from {
            out = out.replace(&other, to);
        }
        let other = from.replace('/', "\\");
        if &other != from {
            out = out.replace(&other, to);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scrub_replaces_the_longest_first_in_both_slash_directions() {
        let pairs = vec![
            ("C:\\home".to_owned(), "~".to_owned()),
            ("C:\\home\\out".to_owned(), "<out>".to_owned()),
            ("abc-123".to_owned(), "<workspace>".to_owned()),
        ];
        assert_eq!(
            scrub("C:/home/out/x and C:\\home\\y in abc-123", &pairs),
            "<out>/x and ~\\y in <workspace>"
        );
    }

    #[test]
    fn a_step_is_reused_only_with_its_last_settled_key_and_never_when_forced() {
        let dir = tempfile::tempdir().unwrap();
        let steps = Steps::new(dir.path(), false, vec![]);
        let some = || Some(());
        assert_eq!(steps.reuse("g6", "k1", some).unwrap(), None);
        steps.settle("g6", "k1", true).unwrap();
        assert_eq!(steps.reuse("g6", "k1", some).unwrap(), Some(()));
        assert_eq!(
            Steps::new(dir.path(), true, vec![])
                .reuse("g6", "k1", some)
                .unwrap(),
            None
        );
        steps.settle("g6", "k1", true).unwrap();
        steps.forget("g6").unwrap();
        assert_eq!(steps.reuse("g6", "k1", some).unwrap(), None);
    }

    #[test]
    fn a_step_that_does_not_settle_leaves_no_key() {
        let dir = tempfile::tempdir().unwrap();
        let steps = Steps::new(dir.path(), false, vec![]);
        steps.settle("g6", "k1", true).unwrap();
        steps.settle("g6", "k1", false).unwrap();
        assert_eq!(steps.reuse("g6", "k1", || Some(())).unwrap(), None);
    }

    /// The case that defeats a key written only on success: the inputs change, the step fails
    /// part-way (returning an error before it settles), and the inputs change back. The old key
    /// must not survive the failure.
    #[test]
    fn a_step_that_fails_after_its_inputs_changed_leaves_no_key_for_the_old_inputs() {
        let dir = tempfile::tempdir().unwrap();
        let steps = Steps::new(dir.path(), false, vec![]);
        steps.settle("generate", "old", true).unwrap();
        let failed = || -> Result<(), Error> {
            if steps.reuse("generate", "new", || Some(()))?.is_some() {
                return Ok(());
            }
            Err(Error::Step("the assembler failed".into()))
        };
        assert!(failed().is_err());
        assert_eq!(steps.reuse("generate", "old", || Some(())).unwrap(), None);
    }

    #[test]
    fn a_step_that_runs_after_a_missed_carry_says_why_in_its_detail() {
        let dir = tempfile::tempdir().unwrap();
        let mut steps = Steps::new(dir.path(), false, vec![]);
        steps.missed(
            "fixture-gates",
            "not carried from x: it did not settle there",
        );
        steps
            .finish("fixture-gates", Instant::now(), Ok(Done::Ran))
            .unwrap();
        steps.finish("g6", Instant::now(), Ok(Done::Ran)).unwrap();
        assert_eq!(
            steps.list()[0].detail.as_deref(),
            Some("not carried from x: it did not settle there")
        );
        assert_eq!(steps.list()[1].detail, None);
    }

    #[test]
    fn a_fresh_key_whose_result_cannot_be_read_back_is_removed() {
        let dir = tempfile::tempdir().unwrap();
        let steps = Steps::new(dir.path(), false, vec![]);
        steps.settle("g5", "k", true).unwrap();
        assert_eq!(steps.reuse::<()>("g5", "k", || None).unwrap(), None);
        assert_eq!(steps.reuse("g5", "k", || Some(())).unwrap(), None);
    }
}
