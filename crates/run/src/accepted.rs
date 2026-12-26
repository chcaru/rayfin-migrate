//! Accepted deviations (decision D11): failures a named person has accepted, with a reason.
//!
//! A report is accepted when every gate passes, or when a named reviewer has accepted each
//! remaining failure as a recorded deviation. The record is `apps/<slug>/accepted-deviations.yaml`
//! in the fleet, written by a person and reviewed like any change:
//!
//! ```yaml
//! version: 1
//! accepted:
//!   - gate: g5            # g1, g4a, g4b, liveData, g5, g6 or connector
//!     subject: Dashboard  # as the scorecard's failed check names it
//!     check: idleLoad
//!     reason: The platform's cold start; see lever 4.
//!     acceptedBy: A. Person
//!   - gate: g4b
//!     mode: live          # G4a and G4b only: fixture or live
//!     subject: Dashboard/Title
//!     check: rectangle
//!     reason: ...
//!     acceptedBy: ...
//!   - gate: modules       # a worksheet's states unserved by name, by the construct they need
//!     subject: Worksheet
//!     cause: actionFilter
//!     reason: ...
//!     acceptedBy: ...
//! ```
//!
//! The rules:
//!
//! - An entry accepts one failed check, named by gate, mode, subject and check exactly as the
//!   scorecard's `failedChecks` names it. Never a gate as a whole, never a check that did not
//!   fail. An entry that is not valid (a gate that cannot be accepted, no reason, no name, a
//!   duplicate) is listed and accepts nothing.
//! - An entry with a `cause` in place of a `check` (only `gate: modules`) accepts the states of
//!   one named worksheet's query module that are unserved for that cause: each state whose every
//!   cause has such an entry for the worksheet. It never accepts another worksheet's states, and
//!   it changes no worksheet's class: a worksheet passing with states unserved stays that.
//!   It is in use while the worksheet has a state unserved for the cause; once the module serves
//!   them all it is stale.
//! - An entry that matches no failed check is one of two things. **Stale** when this run made
//!   the check and it passed (its subject passed the gate in that mode as a whole): the
//!   deviation is no longer needed, and the run fails until a person removes it, because an
//!   excuse nobody needs is how a later failure of the same check would pass unseen. **Unused**
//!   when this run did not make the check or cannot tell it passed (the gate did not run, was
//!   not evaluable, or failed on other checks of the subject): listed, and it accepts nothing.
//! - G0, failed steps, placeholders, unplanned worksheets and the fleet's checks cannot be
//!   accepted: they are not checks of the app's behaviour but of the run's completeness.
//! - The file is read through git, never from the working tree, so only what was committed
//!   counts, and from the fleet's authority: when the checkout has a remote (`origin`, or its
//!   only remote), the commit the remote's `main` is at **now**, as `git ls-remote` reports it,
//!   fetched when the checkout does not have it; only a fleet with no remote is read from its
//!   local `main`. A local commit, or a moved remote-tracking ref, accepts nothing. A remote that
//!   cannot be asked is an error the run fails on: its verdict would otherwise rest on a copy
//!   that may hold a deviation the remote has since withdrawn. The scorecard records which branch
//!   was read and its commit.
//!
//! The tool cannot write one: [`Entry`] can only be read (it implements `Deserialize`, not
//! `Serialize`), no flag adds an entry, landing refuses generated output that holds the file and
//! regeneration always keeps `main`'s copy, never the tool's. That a person, not an agent,
//! wrote the entry rests on the fleet's review of changes to `main`.

use std::collections::BTreeMap;
use std::path::Path;

use rfm_ir::gates::{
    Acceptance, AcceptedDeviations, DashboardScore, DataMode, DeviationEntry, FailedCheck,
    GateCard, GateId, GateOutcome, InvalidDeviation, WorksheetScore,
};
use serde::Deserialize;

use crate::Error;
use crate::git::Git;

/// The file's name in the app's directory.
pub const FILE: &str = "accepted-deviations.yaml";

/// The version of the file's format.
pub const VERSION: u32 = 1;

/// The branch the file is read from: the remote's when the checkout has one.
pub const SOURCE: &str = "main";

/// Git's environment for asking a remote: never a prompt, from git or a credential manager.
const NO_PROMPT: [(&str, &str); 2] = [("GIT_TERMINAL_PROMPT", "0"), ("GCM_INTERACTIVE", "never")];

/// The file as written.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct File {
    version: u32,
    #[serde(default)]
    accepted: Option<Vec<Entry>>,
}

/// One entry as written: read only.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Entry {
    gate: Option<String>,
    #[serde(default)]
    mode: Option<String>,
    subject: Option<String>,
    #[serde(default)]
    check: Option<String>,
    #[serde(default)]
    cause: Option<String>,
    #[serde(default)]
    reason: Option<String>,
    #[serde(default)]
    accepted_by: Option<String>,
}

impl Entry {
    fn shown(&self) -> DeviationEntry {
        let text = |v: &Option<String>| v.clone().unwrap_or_default();
        DeviationEntry {
            gate: text(&self.gate),
            mode: self.mode.clone(),
            subject: text(&self.subject),
            check: text(&self.check),
            cause: self.cause.clone(),
            reason: text(&self.reason),
            accepted_by: text(&self.accepted_by),
        }
    }
}

/// The file of an app, as read.
#[derive(Debug, Clone, Default)]
pub struct Loaded {
    /// The file, relative to the fleet's root.
    pub file: String,
    /// The branch read: `main`, or `<remote>/main` as the remote reported it.
    pub source: String,
    /// The commit of that branch, when it exists.
    pub commit: Option<String>,
    /// The entries, in the file's order.
    pub entries: Vec<Entry>,
    /// Why the file could not be read.
    pub error: Option<String>,
}

/// The path of an app's file, relative to the fleet's root.
#[must_use]
pub fn path(slug: &str) -> String {
    format!("apps/{slug}/{FILE}")
}

/// Reads the app's file from the fleet checkout at `root`: from the commit its remote's `main` is
/// at now, or from its local `main` when it has no remote. A checkout, a branch or a file that
/// does not exist is no entries; a file that cannot be read or parsed, or a remote that cannot be
/// asked, is an error the run fails on.
#[must_use]
pub fn read(root: &Path, slug: &str) -> Loaded {
    let file = path(slug);
    let mut loaded = Loaded {
        file: file.clone(),
        source: SOURCE.to_owned(),
        ..Loaded::default()
    };
    if !root.join(".git").exists() {
        return loaded;
    }
    let git = Git::new(root);
    let result = (|| -> Result<(Option<String>, Option<Vec<u8>>), Error> {
        let (source, commit) = authority(&git)?;
        loaded.source = source;
        let Some(commit) = commit else {
            return Ok((None, None));
        };
        let bytes = git.show(&commit, &file)?;
        Ok((Some(commit), bytes))
    })();
    let source = loaded.source.clone();
    match result {
        Ok((commit, bytes)) => {
            loaded.commit = commit;
            if let Some(bytes) = bytes {
                match parse(&String::from_utf8_lossy(&bytes)) {
                    Ok(entries) => loaded.entries = entries,
                    Err(why) => loaded.error = Some(format!("{file} on {source}: {why}")),
                }
            }
        }
        Err(error) => loaded.error = Some(format!("{file} on {source}: {error}")),
    }
    loaded
}

/// The branch the file is read from and its commit, when it exists. With a remote (`origin`, or
/// the only one), the commit the remote's `main` is at now, fetched when the checkout lacks it;
/// without one, the local `main`.
fn authority(git: &Git) -> Result<(String, Option<String>), Error> {
    let remotes = git.remotes()?;
    let remote = if remotes.iter().any(|r| r == "origin") {
        Some("origin")
    } else {
        match remotes.as_slice() {
            [] => None,
            [only] => Some(only.as_str()),
            _ => {
                return Err(Error::Usage(format!(
                    "the fleet checkout has several remotes and none is `origin` ({}), so the \
                     branch that holds its accepted deviations is ambiguous",
                    remotes.join(", ")
                )));
            }
        }
    };
    let Some(remote) = remote else {
        return Ok((
            SOURCE.to_owned(),
            git.resolve(&format!("refs/heads/{SOURCE}"))?,
        ));
    };
    let source = format!("{remote}/{SOURCE}");
    let branch = format!("refs/heads/{SOURCE}");
    let args = ["ls-remote", "--exit-code", remote, branch.as_str()];
    let output = git.output(&args, None, &NO_PROMPT)?;
    // `--exit-code`: 2 when the remote has no such branch.
    if output.status.code() == Some(2) {
        return Ok((source, None));
    }
    if !output.status.success() {
        return Err(Error::Step(format!(
            "cannot ask the remote `{remote}` where its {SOURCE} is: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    let listed = String::from_utf8_lossy(&output.stdout);
    let commit = listed
        .lines()
        .filter_map(|line| line.split_once('\t'))
        .find(|(_, name)| *name == branch)
        .map(|(id, _)| id.to_owned())
        .ok_or_else(|| {
            Error::Step(format!(
                "the remote `{remote}` listed no {branch}: {}",
                listed.trim()
            ))
        })?;
    if !git.succeeds(&["cat-file", "-e", &format!("{commit}^{{commit}}")])? {
        git.run_with(
            &["fetch", "--quiet", "--no-tags", remote, branch.as_str()],
            None,
            &NO_PROMPT,
        )?;
    }
    Ok((source, Some(commit)))
}

/// Parses the file's text.
///
/// # Errors
///
/// When the text is not the format's YAML, or its version is not [`VERSION`].
pub fn parse(text: &str) -> Result<Vec<Entry>, String> {
    let file: File = rfm_ir::catalog::yaml::from_str(text).map_err(|e| e.to_string())?;
    if file.version != VERSION {
        return Err(format!(
            "version {} is not supported (expected {VERSION})",
            file.version
        ));
    }
    Ok(file.accepted.unwrap_or_default())
}

/// A failed check's identifier.
type Key = (GateId, Option<DataMode>, String, String);

fn key(check: &FailedCheck) -> Key {
    (
        check.gate,
        check.mode,
        check.subject.clone(),
        check.check.clone(),
    )
}

/// What a valid entry names: one failed check, or a worksheet's states unserved for one cause.
enum Named {
    Check(Key),
    /// The worksheet and the construct serving its states needs.
    Cause(String, String),
}

/// What an entry names, or why it is not valid.
fn validate(entry: &Entry) -> Result<(Named, Acceptance), String> {
    if entry.cause.is_some() {
        return validate_cause(entry);
    }
    let (key, acceptance) = validate_check(entry)?;
    Ok((Named::Check(key), acceptance))
}

/// An entry by cause: `gate: modules`, the worksheet as subject, the construct as cause, no check
/// and no mode.
fn validate_cause(entry: &Entry) -> Result<(Named, Acceptance), String> {
    let gate = entry.gate.as_deref().map(str::trim).unwrap_or_default();
    if gate != "modules" {
        return Err(format!(
            "`cause` is for `gate: modules` (a worksheet's states unserved by name), not `gate: {gate}`"
        ));
    }
    if entry.mode.is_some() {
        return Err("modules has no `mode`".into());
    }
    if entry.check.is_some() {
        return Err("an entry names a `check` or a `cause`, not both".into());
    }
    let present = |field: &str, value: &Option<String>| -> Result<String, String> {
        value
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(str::to_owned)
            .ok_or_else(|| format!("`{field}` is missing or empty"))
    };
    let subject = present("subject", &entry.subject)?;
    let cause = present("cause", &entry.cause)?;
    let reason = present("reason", &entry.reason)?;
    let accepted_by = present("acceptedBy", &entry.accepted_by)?;
    Ok((
        Named::Cause(subject, cause),
        Acceptance {
            reason,
            accepted_by,
        },
    ))
}

/// The failed check an entry names, or why it is not valid.
fn validate_check(entry: &Entry) -> Result<(Key, Acceptance), String> {
    let present = |field: &str, value: &Option<String>| -> Result<String, String> {
        value
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(str::to_owned)
            .ok_or_else(|| format!("`{field}` is missing or empty"))
    };
    let gate_text = present("gate", &entry.gate)?;
    let gate: GateId = serde_json::from_value(serde_json::Value::String(gate_text.clone()))
        .map_err(|_| format!("`gate: {gate_text}` is not a gate"))?;
    if gate == GateId::G0 {
        return Err("G0 cannot be accepted: the staged data must equal the extract".into());
    }
    let mode = match (gate, entry.mode.as_deref().map(str::trim)) {
        (GateId::G4a | GateId::G4b | GateId::G4c | GateId::G3, Some(text)) => Some(
            serde_json::from_value::<DataMode>(serde_json::Value::String(text.to_owned()))
                .map_err(|_| format!("`mode: {text}` is not `fixture` or `live`"))?,
        ),
        (GateId::G4a | GateId::G4b | GateId::G4c | GateId::G3, None) => {
            return Err(format!(
                "`mode` (`fixture` or `live`) is required for {}",
                gate.label()
            ));
        }
        (_, Some(_)) => {
            return Err(format!("{} has no `mode`", gate.label()));
        }
        (_, None) => None,
    };
    let subject = present("subject", &entry.subject)?;
    let check = present("check", &entry.check)?;
    let reason = present("reason", &entry.reason)?;
    let accepted_by = present("acceptedBy", &entry.accepted_by)?;
    Ok((
        (gate, mode, subject, check),
        Acceptance {
            reason,
            accepted_by,
        },
    ))
}

/// What a run established about its subjects, for telling a stale entry (its check was made and
/// passed) from an unused one.
#[derive(Clone, Copy)]
pub struct Evidence<'a> {
    /// The gates.
    pub gates: &'a [GateCard],
    /// The worksheets.
    pub worksheets: &'a [WorksheetScore],
    /// The dashboards.
    pub dashboards: &'a [DashboardScore],
}

impl Evidence<'_> {
    /// Whether this run made the check `key` names and it passed: its subject passed the gate in
    /// that mode as a whole, so none of the subject's checks failed. Where the scorecard has no
    /// outcome per subject (G5, G6, the connector), the gate as a whole passed.
    fn passed(&self, (gate, mode, subject, check): &Key) -> bool {
        let pass = |outcome: Option<GateOutcome>| outcome == Some(GateOutcome::Pass);
        match gate {
            GateId::G1
                if subject == crate::score::WORKBOOK_SUBJECT
                    && check == crate::score::NONE_JUDGED =>
            {
                self.worksheets
                    .iter()
                    .any(|w| matches!(w.g1, Some(GateOutcome::Pass | GateOutcome::Fail)))
            }
            GateId::G1 => self
                .worksheets
                .iter()
                .any(|w| w.worksheet == *subject && pass(w.g1)),
            GateId::G4a => self.worksheets.iter().any(|w| {
                w.worksheet == *subject
                    && pass(match mode {
                        Some(DataMode::Fixture) => w.g4a_fixture,
                        Some(DataMode::Live) => w.g4a_live,
                        None => None,
                    })
            }),
            GateId::LiveData => self
                .worksheets
                .iter()
                .any(|w| w.query.as_deref() == Some(subject.as_str()) && pass(w.live_data)),
            // `<scenario>/<worksheet>`: the worksheet passed in every scenario that has it.
            GateId::G3 if check != "scenario" => self.worksheets.iter().any(|w| {
                subject
                    .strip_suffix(w.worksheet.as_str())
                    .is_some_and(|rest| rest.ends_with('/'))
                    && pass(match mode {
                        Some(DataMode::Fixture) => w.g3_fixture,
                        Some(DataMode::Live) => w.g3_live,
                        None => None,
                    })
            }),
            // A partial module's condition is served once the module is complete.
            GateId::Modules if check.starts_with("module:") => self
                .worksheets
                .iter()
                .any(|w| w.worksheet == *subject && w.module.is_some() && w.unserved.is_empty()),
            GateId::Modules if check == rfm_ir::gates::MODULE_CONFORMANCE_CHECK => self
                .worksheets
                .iter()
                .any(|w| w.query.as_deref() == Some(subject.as_str()) && pass(w.conformance)),
            // `domain:<field>` on a worksheet: that control passed, whatever its worksheet's
            // other controls did.
            GateId::Domains => {
                check
                    .strip_prefix(crate::score::DOMAIN_CHECK)
                    .is_some_and(|field| {
                        self.worksheets.iter().any(|w| {
                            w.worksheet == *subject
                                && w.domains
                                    .as_ref()
                                    .is_some_and(|d| d.passed.iter().any(|f| f == field))
                        })
                    })
            }
            GateId::G4b => self.dashboards.iter().any(|d| {
                (*subject == d.dashboard
                    || subject
                        .strip_prefix(d.dashboard.as_str())
                        .is_some_and(|rest| rest.starts_with('/')))
                    && pass(match mode {
                        Some(DataMode::Fixture) => d.g4b_fixture,
                        Some(DataMode::Live) => d.g4b_live,
                        None => None,
                    })
            }),
            // `<dashboard>/<zone>`: the dashboard passed G4c in the mode.
            GateId::G4c if mode.is_some() => self.dashboards.iter().any(|d| {
                subject
                    .strip_prefix(d.dashboard.as_str())
                    .is_some_and(|rest| rest.starts_with('/'))
                    && pass(match mode {
                        Some(DataMode::Fixture) => d.g4c_fixture,
                        Some(DataMode::Live) => d.g4c_live,
                        None => None,
                    })
            }),
            // G2's scorecard has no outcome per subject: the card passed. A check named without a
            // mode stands for the gate in every mode it ran in (G5's card is the live one): every
            // such card passed.
            GateId::G0
            | GateId::G2
            | GateId::G3
            | GateId::G4c
            | GateId::G6
            | GateId::G5
            | GateId::Connector
            | GateId::Modules => {
                let mut cards = self
                    .gates
                    .iter()
                    .filter(|g| g.gate == *gate && (mode.is_none() || g.mode == *mode))
                    .peekable();
                cards.peek().is_some() && cards.all(|g| pass(g.outcome))
            }
        }
    }
}

/// Marks the failed checks the entries accept and summarizes the file: what matched, what is
/// stale (its check passed in this run), what is unused (its check was not made), what is not
/// valid.
pub fn apply(
    checks: &mut [FailedCheck],
    loaded: &Loaded,
    evidence: Evidence<'_>,
) -> AcceptedDeviations {
    let mut summary = AcceptedDeviations {
        file: loaded.file.clone(),
        source: loaded.source.clone(),
        commit: loaded.commit.clone(),
        entries: loaded.entries.len(),
        matched: 0,
        stale: Vec::new(),
        unused: Vec::new(),
        invalid: Vec::new(),
        error: loaded.error.clone(),
    };
    if loaded.error.is_some() {
        return summary;
    }
    let mut valid: BTreeMap<Key, (usize, Acceptance)> = BTreeMap::new();
    let mut causes: BTreeMap<(String, String), (usize, Acceptance)> = BTreeMap::new();
    for (index, entry) in loaded.entries.iter().enumerate() {
        let first = |named: &Named| match named {
            Named::Check(key) => valid.get(key).map(|(first, _)| *first),
            Named::Cause(subject, cause) => causes
                .get(&(subject.clone(), cause.clone()))
                .map(|(first, _)| *first),
        };
        match validate(entry) {
            Ok((named, acceptance)) => {
                if let Some(first) = first(&named) {
                    summary.invalid.push(InvalidDeviation {
                        entry: index + 1,
                        message: format!("a duplicate of entry {}", first + 1),
                    });
                } else {
                    match named {
                        Named::Check(key) => {
                            valid.insert(key, (index, acceptance));
                        }
                        Named::Cause(subject, cause) => {
                            causes.insert((subject, cause), (index, acceptance));
                        }
                    }
                }
            }
            Err(message) => summary.invalid.push(InvalidDeviation {
                entry: index + 1,
                message,
            }),
        }
    }
    let mut used = vec![false; loaded.entries.len()];
    for check in checks.iter_mut() {
        if let Some((index, acceptance)) = valid.get(&key(check)) {
            check.accepted = Some(acceptance.clone());
            used[*index] = true;
            summary.matched += 1;
        } else if let Some(indices) = by_cause(check, &causes, evidence) {
            // The earliest entry's acceptance stands for the state; every entry it needed is used.
            let earliest = indices.iter().min_by_key(|at| causes[*at].0);
            check.accepted = earliest.map(|at| causes[at].1.clone());
            for at in &indices {
                used[causes[at].0] = true;
            }
            summary.matched += 1;
        }
    }
    // An entry by cause is in use while the worksheet still has a state unserved for its cause,
    // even when another construct of the same state has no entry and the check stays failed.
    for ((subject, cause), (index, _)) in &causes {
        if evidence
            .worksheets
            .iter()
            .any(|w| w.worksheet == *subject && w.unserved_causes.contains_key(cause))
        {
            used[*index] = true;
        }
    }
    let mut unmatched: Vec<(usize, Option<&Key>, Option<&String>)> = valid
        .iter()
        .filter(|(_, (index, _))| !used[*index])
        .map(|(key, (index, _))| (*index, Some(key), None))
        .chain(
            causes
                .iter()
                .filter(|(_, (index, _))| !used[*index])
                .map(|((subject, _), (index, _))| (*index, None, Some(subject))),
        )
        .collect();
    unmatched.sort_unstable_by_key(|(index, _, _)| *index);
    for (index, key, subject) in unmatched {
        let shown = loaded.entries[index].shown();
        let passed = match (key, subject) {
            (Some(key), _) => evidence.passed(key),
            // A worksheet whose module this run built and that serves every state for the cause.
            (None, Some(subject)) => evidence
                .worksheets
                .iter()
                .any(|w| w.worksheet == *subject && w.module.is_some()),
            (None, None) => false,
        };
        if passed {
            summary.stale.push(shown);
        } else {
            summary.unused.push(shown);
        }
    }
    summary
}

/// The entries by cause that accept a failed check: an unserved state of a worksheet's module
/// whose every cause has an entry for that worksheet. `None` when the check is not such a state
/// or one of its causes has no entry.
fn by_cause(
    check: &FailedCheck,
    causes: &BTreeMap<(String, String), (usize, Acceptance)>,
    evidence: Evidence<'_>,
) -> Option<Vec<(String, String)>> {
    if causes.is_empty() || check.gate != GateId::Modules || !check.check.starts_with("module:") {
        return None;
    }
    let sheet = evidence
        .worksheets
        .iter()
        .find(|w| w.worksheet == check.subject)?;
    let needed: Vec<(String, String)> = sheet
        .unserved_causes
        .iter()
        .filter(|(_, checks)| checks.contains(&check.check))
        .map(|(cause, _)| (check.subject.clone(), cause.clone()))
        .collect();
    (!needed.is_empty() && needed.iter().all(|k| causes.contains_key(k))).then_some(needed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn failed(gate: GateId, mode: Option<DataMode>, subject: &str, check: &str) -> FailedCheck {
        FailedCheck {
            gate,
            mode,
            subject: subject.into(),
            check: check.into(),
            message: "it failed".into(),
            accepted: None,
        }
    }

    fn loaded(text: &str) -> Loaded {
        Loaded {
            file: path("app"),
            source: SOURCE.into(),
            commit: Some("c0ffee".into()),
            entries: parse(text).unwrap(),
            error: None,
        }
    }

    /// A run that established nothing.
    const NONE: Evidence<'static> = Evidence {
        gates: &[],
        worksheets: &[],
        dashboards: &[],
    };

    const IDLE: &str = "\
version: 1
accepted:
  - gate: g5
    subject: Dashboard
    check: idleLoad
    reason: The platform's cold start.
    acceptedBy: A. Person
";

    #[test]
    fn an_entry_accepts_exactly_the_failed_check_it_names() {
        let mut checks = vec![
            failed(GateId::G5, None, "Dashboard", "idleLoad"),
            failed(GateId::G5, None, "Dashboard", "warmCeiling"),
        ];
        let summary = apply(&mut checks, &loaded(IDLE), NONE);
        assert_eq!(
            checks[0].accepted,
            Some(Acceptance {
                reason: "The platform's cold start.".into(),
                accepted_by: "A. Person".into()
            })
        );
        assert_eq!(checks[1].accepted, None, "never by gate alone");
        assert_eq!(summary.matched, 1);
        assert!(summary.stale.is_empty() && summary.invalid.is_empty());
    }

    #[test]
    fn an_entry_that_matches_no_failed_check_is_stale_when_its_check_passed_else_unused() {
        let mut checks = vec![failed(GateId::G5, None, "Other", "idleLoad")];
        let summary = apply(&mut checks, &loaded(IDLE), NONE);
        assert_eq!(checks[0].accepted, None);
        assert_eq!(summary.matched, 0);
        assert!(
            summary.stale.is_empty(),
            "G5 did not pass: not known to be made"
        );
        assert_eq!(summary.unused.len(), 1);
        assert_eq!(summary.unused[0].check, "idleLoad");

        // G5 passed as a whole: the idle load was measured and held, the entry is stale.
        let gates = [GateCard {
            gate: GateId::G5,
            mode: None,
            outcome: Some(GateOutcome::Pass),
            reason: None,
            passing: None,
            accepted: None,
            report: None,
            coverage: None,
        }];
        let passed = Evidence {
            gates: &gates,
            ..NONE
        };
        let summary = apply(&mut [], &loaded(IDLE), passed);
        assert_eq!(summary.stale.len(), 1);
        assert!(summary.unused.is_empty());

        // Per subject and mode: a worksheet that passed G4a live, one that did not run.
        let text = "\
version: 1
accepted:
  - gate: g4a
    mode: live
    subject: Passed
    check: data
    reason: r
    acceptedBy: A. Person
  - gate: g4a
    mode: fixture
    subject: Passed
    check: data
    reason: r
    acceptedBy: A. Person
  - gate: g4b
    mode: live
    subject: Board/Title
    check: rectangle
    reason: r
    acceptedBy: A. Person
";
        let sheet = WorksheetScore {
            worksheet: "Passed".into(),
            planned: true,
            blockers: Vec::new(),
            data_complete: None,
            warnings: Vec::new(),
            component: None,
            layer: None,
            query: None,
            query_print: None,
            dax: true,
            rows: None,
            query_ms: None,
            g1: Some(GateOutcome::Pass),
            g1_cause: None,
            g1_detail: None,
            fused_failure: None,
            fused_detail: None,
            g1_evidence: None,
            reads_clock: false,
            g4a_fixture: None,
            g4a_live: Some(GateOutcome::Pass),
            painted_outlines_fixture: Vec::new(),
            painted_outlines_live: Vec::new(),
            live_data: None,
            live_mismatches: Vec::new(),
            module: None,
            unserved: Vec::new(),
            unserved_causes: BTreeMap::new(),
            omissions: Vec::new(),
            conformance: None,
            changed_by_hand: false,
            g3_fixture: None,
            g3_live: None,
            tooltips: None,
            domains: None,
        };
        let board = DashboardScore {
            dashboard: "Board".into(),
            zones: 1,
            placeholders: Vec::new(),
            omissions: Vec::new(),
            g4b_fixture: None,
            g4b_live: Some(GateOutcome::Pass),
            g4c_fixture: None,
            g4c_live: None,
            unchecked_zones: BTreeMap::new(),
            header_issues: BTreeMap::new(),
        };
        let evidence = Evidence {
            gates: &[],
            worksheets: std::slice::from_ref(&sheet),
            dashboards: std::slice::from_ref(&board),
        };
        let summary = apply(&mut [], &loaded(text), evidence);
        let names = |entries: &[DeviationEntry]| -> Vec<String> {
            entries
                .iter()
                .map(|e| format!("{} {:?} {}", e.gate, e.mode, e.subject))
                .collect()
        };
        assert_eq!(
            names(&summary.stale),
            [
                "g4a Some(\"live\") Passed",
                "g4b Some(\"live\") Board/Title"
            ]
        );
        assert_eq!(names(&summary.unused), ["g4a Some(\"fixture\") Passed"]);
    }

    #[test]
    fn a_filter_controls_deviation_is_known_stale_by_that_control_alone() {
        let text = "\
version: 1
accepted:
  - gate: domains
    subject: W
    check: \"domain:[Month]\"
    reason: r
    acceptedBy: A. Person
  - gate: domains
    subject: W
    check: \"domain:[Year]\"
    reason: r
    acceptedBy: A. Person
";
        // [Year] still fails and is accepted; [Month] now passes though its worksheet fails.
        let mut checks = vec![failed(GateId::Domains, None, "W", "domain:[Year]")];
        let mut sheet = partial("W", &[]);
        sheet.domains = Some(rfm_ir::gates::SheetDomains {
            outcome: GateOutcome::Fail,
            rules: BTreeMap::new(),
            not_judged: BTreeMap::new(),
            failures: vec!["[Year]: lists 5".into()],
            passed: vec!["[Month]".into()],
        });
        let evidence = Evidence {
            worksheets: std::slice::from_ref(&sheet),
            ..NONE
        };
        let summary = apply(&mut checks, &loaded(text), evidence);
        assert!(checks[0].accepted.is_some());
        assert_eq!(summary.matched, 1);
        assert_eq!(
            summary
                .stale
                .iter()
                .map(|e| e.check.as_str())
                .collect::<Vec<_>>(),
            ["domain:[Month]"]
        );
        assert!(summary.unused.is_empty());
    }

    #[test]
    fn entries_without_a_name_a_reason_or_a_valid_gate_accept_nothing() {
        let text = "\
version: 1
accepted:
  - gate: g5
    subject: Dashboard
    check: idleLoad
    reason: The platform's cold start.
    acceptedBy:
  - gate: g5
    subject: Dashboard
    check: warmCeiling
    acceptedBy: A. Person
  - gate: g0
    subject: staging
    check: rows
    reason: r
    acceptedBy: A. Person
  - gate: g4b
    subject: Dashboard/Title
    check: rectangle
    reason: r
    acceptedBy: A. Person
  - gate: g4b
    mode: live
    subject: Dashboard/Title
    check: rectangle
    reason: r
    acceptedBy: A. Person
  - gate: g4b
    mode: live
    subject: Dashboard/Title
    check: rectangle
    reason: again
    acceptedBy: B. Person
";
        let mut checks = vec![
            failed(GateId::G5, None, "Dashboard", "idleLoad"),
            failed(GateId::G5, None, "Dashboard", "warmCeiling"),
            failed(
                GateId::G4b,
                Some(DataMode::Fixture),
                "Dashboard/Title",
                "rectangle",
            ),
            failed(
                GateId::G4b,
                Some(DataMode::Live),
                "Dashboard/Title",
                "rectangle",
            ),
        ];
        let summary = apply(&mut checks, &loaded(text), NONE);
        assert_eq!(checks[0].accepted, None, "no name");
        assert_eq!(checks[1].accepted, None, "no reason");
        assert_eq!(
            checks[2].accepted, None,
            "the mode is part of the identifier"
        );
        assert_eq!(
            checks[3].accepted.as_ref().map(|a| a.accepted_by.as_str()),
            Some("A. Person"),
            "the first of two duplicates"
        );
        let invalid: Vec<usize> = summary.invalid.iter().map(|i| i.entry).collect();
        assert_eq!(invalid, [1, 2, 3, 4, 6], "{:?}", summary.invalid);
        assert!(summary.invalid[2].message.contains("G0 cannot be accepted"));
        assert!(summary.invalid[3].message.contains("`mode`"));
        assert!(summary.stale.is_empty());
    }

    fn partial(name: &str, causes: &[(&str, &[&str])]) -> WorksheetScore {
        let unserved_causes: BTreeMap<String, Vec<String>> = causes
            .iter()
            .map(|(cause, checks)| {
                (
                    (*cause).to_owned(),
                    checks.iter().map(|c| (*c).to_owned()).collect(),
                )
            })
            .collect();
        let unserved: std::collections::BTreeSet<String> =
            unserved_causes.values().flatten().cloned().collect();
        WorksheetScore {
            worksheet: name.into(),
            planned: true,
            blockers: Vec::new(),
            data_complete: None,
            warnings: Vec::new(),
            component: None,
            layer: None,
            query: Some(format!("q_{name}")),
            query_print: None,
            dax: true,
            rows: None,
            query_ms: None,
            g1: Some(GateOutcome::Pass),
            g1_cause: None,
            g1_detail: None,
            fused_failure: None,
            fused_detail: None,
            g1_evidence: None,
            reads_clock: false,
            g4a_fixture: None,
            g4a_live: None,
            painted_outlines_fixture: Vec::new(),
            painted_outlines_live: Vec::new(),
            live_data: None,
            live_mismatches: Vec::new(),
            module: Some(rfm_ir::plan::ModuleStatus::Partial),
            unserved: unserved.into_iter().collect(),
            unserved_causes,
            omissions: Vec::new(),
            conformance: None,
            changed_by_hand: false,
            g3_fixture: None,
            g3_live: None,
            tooltips: None,
            domains: None,
        }
    }

    #[test]
    fn an_entry_by_cause_accepts_one_worksheets_states_unserved_for_it_and_nothing_else() {
        let text = "\
version: 1
accepted:
  - gate: modules
    subject: Sheet
    cause: actionFilter
    reason: selection on a null mark is not served yet
    acceptedBy: A. Person
  - gate: modules
    subject: Served
    cause: actionFilter
    reason: r
    acceptedBy: A. Person
  - gate: modules
    subject: Elsewhere
    cause: actionFilter
    reason: r
    acceptedBy: A. Person
  - gate: g5
    subject: Sheet
    cause: actionFilter
    reason: r
    acceptedBy: A. Person
  - gate: modules
    subject: Sheet
    check: module:x
    cause: actionFilter
    reason: r
    acceptedBy: A. Person
";
        // `module:null` needs only the action filter; `module:both` needs it and a parameter.
        let sheet = partial(
            "Sheet",
            &[
                ("actionFilter", &["module:null", "module:both"]),
                ("parameter", &["module:both"]),
            ],
        );
        let other = partial("Other", &[("actionFilter", &["module:null"])]);
        let served = partial("Served", &[]);
        let worksheets = [sheet, other, served];
        let evidence = Evidence {
            gates: &[],
            worksheets: &worksheets,
            dashboards: &[],
        };
        let mut checks = vec![
            failed(GateId::Modules, None, "Sheet", "module:null"),
            failed(GateId::Modules, None, "Sheet", "module:both"),
            failed(GateId::Modules, None, "Other", "module:null"),
        ];
        let summary = apply(&mut checks, &loaded(text), evidence);
        assert_eq!(
            checks[0].accepted.as_ref().map(|a| a.accepted_by.as_str()),
            Some("A. Person")
        );
        assert_eq!(checks[1].accepted, None, "its other cause has no entry");
        assert_eq!(checks[2].accepted, None, "another worksheet");
        assert_eq!(summary.matched, 1);
        // The served worksheet's entry is stale; the one for a worksheet the run did not build is
        // unused; a cause on another gate, or beside a check, is not valid.
        let subjects = |entries: &[DeviationEntry]| -> Vec<String> {
            entries.iter().map(|e| e.subject.clone()).collect()
        };
        assert_eq!(subjects(&summary.stale), ["Served"]);
        assert_eq!(subjects(&summary.unused), ["Elsewhere"]);
        let invalid: Vec<usize> = summary.invalid.iter().map(|i| i.entry).collect();
        assert_eq!(invalid, [4, 5], "{:?}", summary.invalid);
        assert!(summary.invalid[0].message.contains("gate: modules"));
        assert!(summary.invalid[1].message.contains("not both"));
    }

    #[test]
    fn a_file_in_another_version_or_with_unknown_keys_is_an_error() {
        assert!(parse("version: 2\naccepted: []\n").is_err());
        assert!(
            parse("version: 1\naccepted:\n  - gate: g5\n    scope: everything\n").is_err(),
            "an unknown key is not ignored"
        );
        assert!(parse("version: 1\n").unwrap().is_empty());
    }

    #[test]
    fn the_file_is_read_from_main_never_from_the_working_tree() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let git = |args: &[&str]| {
            let status = std::process::Command::new("git")
                .arg("-C")
                .arg(root)
                .args(args)
                .env("GIT_AUTHOR_NAME", "t")
                .env("GIT_AUTHOR_EMAIL", "t@example.invalid")
                .env("GIT_COMMITTER_NAME", "t")
                .env("GIT_COMMITTER_EMAIL", "t@example.invalid")
                .status()
                .unwrap();
            assert!(status.success(), "git {args:?}");
        };
        assert!(read(root, "app").entries.is_empty(), "no checkout");
        git(&["init", "--quiet", "--initial-branch=main"]);
        let file = root.join(path("app"));
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, IDLE).unwrap();
        let loaded = read(root, "app");
        assert!(
            loaded.entries.is_empty() && loaded.error.is_none(),
            "not committed"
        );
        git(&["add", "."]);
        git(&["commit", "--quiet", "-m", "accept"]);
        let loaded = read(root, "app");
        assert_eq!(loaded.entries.len(), 1);
        assert!(loaded.commit.is_some());
        // An uncommitted change in the working tree, or on another branch, does not count.
        std::fs::write(&file, "version: 1\naccepted: []\n").unwrap();
        assert_eq!(read(root, "app").entries.len(), 1);
        git(&["checkout", "--quiet", "-b", "migrate/app"]);
        git(&["commit", "--quiet", "-am", "drop"]);
        assert_eq!(read(root, "app").entries.len(), 1);
        git(&["checkout", "--quiet", "main"]);
        std::fs::write(&file, "version: 1\naccepted: [oops\n").unwrap();
        git(&["commit", "--quiet", "-am", "break"]);
        assert!(read(root, "app").error.is_some(), "unreadable is an error");
        assert_eq!(
            read(root, "app").source,
            "main",
            "no remote: the local main"
        );
    }

    #[test]
    fn with_a_remote_the_file_is_read_where_the_remotes_main_is_now() {
        let dir = tempfile::tempdir().unwrap();
        let git = |at: &Path, args: &[&str]| -> String {
            let output = std::process::Command::new("git")
                .arg("-C")
                .arg(at)
                .args(args)
                .env("GIT_AUTHOR_NAME", "t")
                .env("GIT_AUTHOR_EMAIL", "t@example.invalid")
                .env("GIT_COMMITTER_NAME", "t")
                .env("GIT_COMMITTER_EMAIL", "t@example.invalid")
                .output()
                .unwrap();
            assert!(output.status.success(), "git {args:?}: {output:?}");
            String::from_utf8_lossy(&output.stdout).trim().to_owned()
        };
        let remote = dir.path().join("remote.git");
        let author = dir.path().join("author");
        let local = dir.path().join("local");
        let text = |p: &Path| p.to_str().unwrap().to_owned();
        git(
            dir.path(),
            &[
                "init",
                "--quiet",
                "--bare",
                "--initial-branch=main",
                &text(&remote),
            ],
        );
        git(
            dir.path(),
            &["clone", "--quiet", &text(&remote), &text(&author)],
        );
        let write = |root: &Path, body: &str| {
            let file = root.join(path("app"));
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(&file, body).unwrap();
        };
        write(&author, IDLE);
        git(&author, &["add", "."]);
        git(&author, &["commit", "--quiet", "-m", "accept"]);
        git(&author, &["push", "--quiet", "origin", "HEAD:main"]);
        git(
            dir.path(),
            &["clone", "--quiet", &text(&remote), &text(&local)],
        );

        let loaded = read(&local, "app");
        assert_eq!(loaded.source, "origin/main");
        assert_eq!(loaded.entries.len(), 1);
        assert_eq!(
            loaded.commit.as_deref(),
            Some(git(&author, &["rev-parse", "HEAD"]).as_str())
        );

        // A local commit on main, and a remote-tracking ref moved to it, accept nothing.
        let two = format!(
            "{IDLE}  - gate: g5\n    subject: Dashboard\n    check: warmCeiling\n    reason: r\n    acceptedBy: B. Person\n"
        );
        write(&local, &two);
        git(&local, &["commit", "--quiet", "-am", "accept more"]);
        git(&local, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
        assert_eq!(read(&local, "app").entries.len(), 1);

        // The remote withdraws the entry: a clone that has not fetched since reads the withdrawal.
        write(&author, "version: 1\naccepted: []\n");
        git(&author, &["commit", "--quiet", "-am", "withdraw"]);
        git(&author, &["push", "--quiet", "origin", "HEAD:main"]);
        let loaded = read(&local, "app");
        assert!(
            loaded.entries.is_empty() && loaded.error.is_none(),
            "{loaded:?}"
        );
        assert_eq!(
            loaded.commit.as_deref(),
            Some(git(&author, &["rev-parse", "HEAD"]).as_str())
        );

        // A remote that cannot be asked is an error, not the last copy seen.
        let nowhere = text(&dir.path().join("nowhere.git"));
        git(&local, &["remote", "set-url", "origin", &nowhere]);
        let loaded = read(&local, "app");
        assert!(loaded.entries.is_empty());
        assert!(
            loaded
                .error
                .as_deref()
                .is_some_and(|e| e.contains("cannot ask the remote")),
            "{loaded:?}"
        );
    }
}
