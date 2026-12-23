//! Two batches compared: every workbook's result, gate outcome, dashboard and worksheet outcome
//! (its place in the truth table among them) and failed check that differs between an earlier portfolio and this one. Two runs of the same
//! inputs that disagree point to a defect (a race, a throttled query, an answer taken in another
//! order) until shown otherwise, so a batch can be asked to say so itself.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use rfm_ir::gates::RunScorecard;
use serde::{Deserialize, Serialize};

use crate::portfolio::{PORTFOLIO_VERSION, Portfolio};
use crate::{Error, util};

/// What differs between an earlier batch and this one.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Comparison {
    /// The earlier portfolio, as given.
    pub earlier: String,
    /// The tool commits, earlier and now, when they differ.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool: Option<[String; 2]>,
    /// Workbooks in both batches.
    pub compared: usize,
    /// Workbooks with at least one difference.
    pub differing: usize,
    /// Differences over every workbook.
    pub differences: usize,
    /// Worksheets that moved between classes, by move (`failing -> passingUnserved`). Both
    /// sides are classed by this tool's rules from their scorecards, so a move is a change in
    /// the worksheet, not in the rules; each row's `worksheets` difference shows the counts as
    /// each batch recorded them.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub class_moves: BTreeMap<String, usize>,
    /// The differences counted by kind and move over every workbook
    /// (`check g4b fixture: missing -> -`, `worksheet g4a fixture: notEvaluable -> pass`), so
    /// that a reader sees what moved before the list. A difference of its own kind (a gate, a
    /// result, wholly migrated) is not counted here; it is short and read in the list.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub moves: BTreeMap<String, usize>,
    /// The formats of the two batches, when they differ: both are compared by this tool's rules
    /// from their scorecards, and what one side's format does not record is set aside
    /// ([`Comparison::set_aside`]), not listed as changed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub formats: Option<[Formats; 2]>,
    /// What was set aside because one side does not record it, with the number of worksheets:
    /// `tooltips` for a worksheet whose scorecard (before version 5) records no tooltips, whose
    /// tooltips, truth and class are then compared on both sides without them.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub set_aside: BTreeMap<String, usize>,
    /// Workbooks of this batch the earlier portfolio does not list but whose run its directory
    /// holds (a portfolio left by `fleet run --only` before it kept every workbook run): compared
    /// from that run's scorecard, without the portfolio's own summary line.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub earlier_unlisted: Vec<String>,
    /// One entry per workbook that differs or is in one batch only, in this batch's order.
    pub workbooks: Vec<WorkbookComparison>,
}

/// The format of one batch: its portfolio's version and the versions of its scorecards.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Formats {
    /// The portfolio's version.
    pub portfolio: u32,
    /// The distinct versions of the scorecards compared, lowest first.
    pub scorecards: Vec<u32>,
}

impl Formats {
    fn text(&self) -> String {
        let cards: Vec<String> = self.scorecards.iter().map(u32::to_string).collect();
        format!(
            "portfolio version {}, scorecards version {}",
            self.portfolio,
            if cards.is_empty() {
                "-".to_owned()
            } else {
                cards.join(" and ")
            }
        )
    }
}

/// What a tooltip line not recorded is set aside as, in [`Comparison::set_aside`].
const TOOLTIPS: &str = "tooltips";

/// One workbook's differences.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkbookComparison {
    /// The manifest id.
    pub id: String,
    /// Whether both runs had the same inputs (the workbook file, the view, the data capture and
    /// the evidence); `None` when a scorecard is missing or one of them does not record an
    /// input the other does. Differences between runs of different inputs are expected; between
    /// runs of the same inputs they are not.
    pub same_inputs: Option<bool>,
    /// The inputs that differ (`workbook`, `view`, `capture`, `evidence`), and those one run
    /// does not record (`capture not recorded earlier`): a batch that captures again compares
    /// runs on a new capture.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inputs: Vec<String>,
    /// What differs.
    pub differences: Vec<Difference>,
}

/// One thing that differs.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Difference {
    /// What: `result`, `gate <id> <mode>`, `dashboard <name> <gate> <mode>`,
    /// `worksheet <name> <field>`, `check <gate> <mode> <subject>` (its value the checks that
    /// failed on the subject, so that a check renamed between runs is one difference, not one
    /// gone and one new), or `workbook`.
    pub what: String,
    /// Earlier; `None` when absent (no check failed, a workbook not in the batch).
    pub earlier: Option<String>,
    /// Now; `None` when absent.
    pub now: Option<String>,
    /// Its kind without the dashboard, worksheet or subject (`worksheet g4a fixture`,
    /// `check g4b live`), by which [`Comparison::moves`] counts it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
}

/// Compares `now`, written to `now_dir`, with the portfolio at `earlier` (its scorecards are
/// read relative to its directory).
///
/// # Errors
///
/// When the earlier portfolio cannot be read.
pub fn compare(earlier: &Path, now: &Portfolio, now_dir: &Path) -> Result<Comparison, Error> {
    compare_only(earlier, now, now_dir, &[])
}

/// As [`compare`], for a batch run on the `selected` workbooks of its manifest (none: all of
/// them): only those are compared, since the portfolio lists the others by their last run; an
/// earlier workbook outside `selected` was not run, not removed, so it is not a difference.
///
/// # Errors
///
/// When the earlier portfolio cannot be read.
pub fn compare_only(
    earlier: &Path,
    now: &Portfolio,
    now_dir: &Path,
    selected: &[String],
) -> Result<Comparison, Error> {
    let mut before: Portfolio = util::read_json(earlier)?;
    if !selected.is_empty() {
        before.rows.retain(|r| selected.contains(&r.id));
    }
    let before_dir = earlier.parent().unwrap_or_else(|| Path::new("."));
    // A directory holding a run cut off is read as no scorecard: what is there is not one run's.
    let finished = |path: &Path| -> Option<RunScorecard> {
        let dir = path.parent().unwrap_or_else(|| Path::new("."));
        crate::unfinished(dir)
            .is_none()
            .then(|| util::read_json(path).ok())?
    };
    let card = |dir: &Path, relative: Option<&String>| -> Option<RunScorecard> {
        finished(&util::join(dir, relative?))
    };
    let mut workbooks = Vec::new();
    let mut compared = 0;
    let mut set_aside = BTreeMap::new();
    let mut earlier_unlisted = Vec::new();
    let mut versions: [BTreeSet<u32>; 2] = Default::default();
    for row in now
        .rows
        .iter()
        .filter(|r| selected.is_empty() || selected.contains(&r.id))
    {
        let b = card(now_dir, row.scorecard.as_ref());
        let old = before.rows.iter().find(|r| r.id == row.id);
        let (a, old_result) = match old {
            Some(old) => (
                card(before_dir, old.scorecard.as_ref()),
                Some(label(&old.result)),
            ),
            None => {
                // A workbook the earlier portfolio does not list but its directory ran.
                let path = crate::batch::run_dir(before_dir, &row.id).join("scorecard.json");
                match finished(&path) {
                    Some(a) => {
                        earlier_unlisted.push(row.id.clone());
                        let result = label(&a.result);
                        (Some(a), Some(result))
                    }
                    None => {
                        workbooks.push(only(&row.id, false));
                        continue;
                    }
                }
            }
        };
        compared += 1;
        let mut differences = Vec::new();
        differ(
            &mut differences,
            "result",
            old_result,
            Some(label(&row.result)),
        );
        if let Some(old) = old {
            differ(
                &mut differences,
                &if before.version < PORTFOLIO_VERSION {
                    format!(
                        "worksheets (earlier as portfolio version {} counted them)",
                        before.version
                    )
                } else {
                    "worksheets".to_owned()
                },
                Some(old.worksheets.line()),
                Some(row.worksheets.line()),
            );
        }
        if let (Some(a), Some(b)) = (&a, &b) {
            versions[0].insert(a.version);
            versions[1].insert(b.version);
            let unrecorded = cards(&mut differences, a, b, before.version < PORTFOLIO_VERSION);
            if unrecorded > 0 {
                *set_aside.entry(TOOLTIPS.to_owned()).or_default() += unrecorded;
            }
        } else {
            differ(
                &mut differences,
                "scorecard",
                a.as_ref().map(|_| "read".to_owned()),
                b.as_ref().map(|_| "read".to_owned()),
            );
        }
        if !differences.is_empty() {
            let (same_inputs, inputs) = match (&a, &b) {
                (Some(a), Some(b)) => inputs(a, b),
                _ => (None, Vec::new()),
            };
            workbooks.push(WorkbookComparison {
                id: row.id.clone(),
                same_inputs,
                inputs,
                differences,
            });
        }
    }
    for old in &before.rows {
        if !now.rows.iter().any(|r| r.id == old.id) {
            workbooks.push(only(&old.id, true));
        }
    }
    let mut class_moves: BTreeMap<String, usize> = BTreeMap::new();
    for d in workbooks.iter().flat_map(|w| &w.differences) {
        if d.what.starts_with("worksheet ") && d.what.ends_with(&format!(" {CLASS}")) {
            let class = |v: &Option<String>| {
                let first = v
                    .as_deref()
                    .and_then(|v| v.split(' ').next())
                    .unwrap_or("-");
                match v {
                    Some(v) if v.ends_with(crate::portfolio::TOOLTIPS_UNRECORDED) => {
                        format!("{first} {}", crate::portfolio::TOOLTIPS_UNRECORDED)
                    }
                    _ => first.to_owned(),
                }
            };
            let (from, to) = (class(&d.earlier), class(&d.now));
            if from != to {
                *class_moves.entry(format!("{from} -> {to}")).or_default() += 1;
            }
        }
    }
    let mut moves: BTreeMap<String, usize> = BTreeMap::new();
    for d in workbooks.iter().flat_map(|w| &w.differences) {
        if let Some(kind) = &d.kind {
            *moves
                .entry(format!(
                    "{kind}: {} -> {}",
                    d.earlier.as_deref().unwrap_or("-"),
                    d.now.as_deref().unwrap_or("-")
                ))
                .or_default() += 1;
        }
    }
    let [earlier_cards, now_cards] = versions;
    let formats = [
        Formats {
            portfolio: before.version,
            scorecards: earlier_cards.into_iter().collect(),
        },
        Formats {
            portfolio: now.version,
            scorecards: now_cards.into_iter().collect(),
        },
    ];
    Ok(Comparison {
        earlier: earlier.display().to_string(),
        tool: (before.tool.commit != now.tool.commit)
            .then(|| [before.tool.commit.clone(), now.tool.commit.clone()]),
        formats: (formats[0] != formats[1]).then_some(formats),
        set_aside,
        earlier_unlisted,
        compared,
        differing: workbooks
            .iter()
            .filter(|w| w.differences.iter().all(|d| d.what != "workbook"))
            .count(),
        differences: workbooks.iter().map(|w| w.differences.len()).sum(),
        class_moves,
        moves,
        workbooks,
    })
}

/// The last word of a worksheet's class key.
const CLASS: &str = "class";
/// The last words of a worksheet's key for the causes of its unserved states.
const UNSERVED: &str = "unserved causes";
/// The value of [`UNSERVED`] on a scorecard that did not record the causes.
const UNRECORDED: &str = "\u{0}unrecorded";

/// Whether two runs had the same inputs, and the inputs that differ or one does not record.
fn inputs(a: &RunScorecard, b: &RunScorecard) -> (Option<bool>, Vec<String>) {
    let (Some(x), Some(y)) = (a.source.workbook(), b.source.workbook()) else {
        return (None, Vec::new());
    };
    let mut differ = Vec::new();
    let mut unknown = Vec::new();
    if x.sha256 != y.sha256 {
        differ.push("workbook".to_owned());
    }
    if x.view_url != y.view_url {
        differ.push("view".to_owned());
    }
    for (name, p, q) in [
        ("capture", &x.capture_sha256, &y.capture_sha256),
        ("evidence", &x.evidence_sha256, &y.evidence_sha256),
    ] {
        match (p, q) {
            (Some(p), Some(q)) if p != q => differ.push(name.to_owned()),
            (None, Some(_)) => unknown.push(format!("{name} not recorded earlier")),
            (Some(_), None) => unknown.push(format!("{name} not recorded now")),
            _ => {}
        }
    }
    let same = if !differ.is_empty() {
        Some(false)
    } else if unknown.is_empty() {
        Some(true)
    } else {
        None
    };
    differ.extend(unknown);
    (same, differ)
}

fn only(id: &str, earlier: bool) -> WorkbookComparison {
    let present = Some("in the batch".to_owned());
    WorkbookComparison {
        id: id.to_owned(),
        same_inputs: None,
        inputs: Vec::new(),
        differences: vec![Difference {
            what: "workbook".to_owned(),
            earlier: earlier.then(|| present.clone()).flatten(),
            now: (!earlier).then_some(present).flatten(),
            kind: None,
        }],
    }
}

/// The differences between two runs' scorecards, into `out`. Returns the number of worksheets
/// whose tooltips one side does not record: their tooltips are set aside, and their truth and
/// class compared on both sides without them.
fn cards(out: &mut Vec<Difference>, a: &RunScorecard, b: &RunScorecard, older: bool) -> usize {
    let no_tooltips: BTreeSet<&str> = a
        .worksheets
        .iter()
        .filter(|w| w.tooltips.is_none())
        .filter(|w| b.worksheets.iter().any(|v| v.worksheet == w.worksheet))
        .chain(
            b.worksheets
                .iter()
                .filter(|w| w.tooltips.is_none())
                .filter(|w| a.worksheets.iter().any(|v| v.worksheet == w.worksheet)),
        )
        .map(|w| w.worksheet.as_str())
        .collect();
    let gates = |card: &RunScorecard| -> BTreeMap<String, String> {
        card.gates
            .iter()
            .map(|g| {
                // The reason is left out: it may carry counts and timings.
                let outcome = g
                    .outcome
                    .as_ref()
                    .map_or_else(|| "not run".to_owned(), label);
                (
                    format!("gate {}{}", label(&g.gate), mode(g.mode.as_ref())),
                    outcome,
                )
            })
            .collect()
    };
    let dashboards = |card: &RunScorecard| -> Keyed {
        let mut map = Keyed::new();
        for d in &card.dashboards {
            for (what, outcome) in [
                ("g4b fixture", &d.g4b_fixture),
                ("g4b live", &d.g4b_live),
                ("g4c fixture", &d.g4c_fixture),
                ("g4c live", &d.g4c_live),
            ] {
                if let Some(outcome) = outcome {
                    map.insert(
                        format!("dashboard {} {what}", d.dashboard),
                        (Some(format!("dashboard {what}")), label(outcome)),
                    );
                }
            }
        }
        map
    };
    let worksheets = |card: &RunScorecard| -> Keyed {
        let mut map = Keyed::new();
        for w in &card.worksheets {
            let name = &w.worksheet;
            let mut map = Field {
                map: &mut map,
                name,
            };
            let aside = no_tooltips.contains(name.as_str());
            map.insert("planned", w.planned.to_string());
            map.insert("query", w.dax.to_string());
            map.insert(
                CLASS,
                if aside {
                    crate::portfolio::class_label_without_tooltips(w, card)
                } else {
                    crate::portfolio::class_label(w, card)
                },
            );
            if !w.unserved.is_empty() {
                let causes: Vec<&str> = w.unserved_causes.keys().map(String::as_str).collect();
                map.insert(
                    UNSERVED,
                    if causes.is_empty() {
                        UNRECORDED.to_owned()
                    } else {
                        causes.join(", ")
                    },
                );
            }
            if let Some(t) = w.tooltips.as_ref().filter(|_| !aside) {
                map.insert(
                    "tooltips",
                    match t.cause() {
                        Some(c) if c != t.line.status.as_str() => {
                            format!("{} {c}", t.line.status.as_str())
                        }
                        _ => t.line.status.as_str().to_owned(),
                    },
                );
            }
            let (verdict, cause) = crate::portfolio::verdict(w);
            let right_aside = aside
                && w.g1 == Some(rfm_ir::gates::GateOutcome::Pass)
                && matches!(
                    verdict,
                    crate::portfolio::Verdict::Pass
                        | crate::portfolio::Verdict::Fail
                        | crate::portfolio::Verdict::TooltipsNotJudged
                );
            map.insert(
                "truth",
                if right_aside {
                    "right (tooltips set aside)".to_owned()
                } else {
                    cause.map_or_else(
                        || verdict.as_str().to_owned(),
                        |cause| format!("{} {cause}", verdict.as_str()),
                    )
                },
            );
            for (what, outcome) in [
                ("g1", &w.g1),
                ("g4a fixture", &w.g4a_fixture),
                ("g4a live", &w.g4a_live),
                ("live data", &w.live_data),
                ("g3 fixture", &w.g3_fixture),
                ("g3 live", &w.g3_live),
                ("module conformance", &w.conformance),
            ] {
                if let Some(outcome) = outcome {
                    map.insert(what, label(outcome));
                }
            }
        }
        map
    };
    maps(out, &plain(gates(a)), &plain(gates(b)));
    maps(out, &dashboards(a), &dashboards(b));
    let (mut wa, mut wb) = (worksheets(a), worksheets(b));
    // A side that did not record the causes of its unserved states says nothing about them.
    let unrecorded: Vec<String> = wa
        .iter()
        .chain(&wb)
        .filter(|(_, v)| v.1 == UNRECORDED)
        .map(|(k, _)| k.clone())
        .collect();
    for key in &unrecorded {
        wa.remove(key);
        wb.remove(key);
    }
    maps(out, &wa, &wb);
    let wholly = |card: &RunScorecard| -> BTreeMap<String, String> {
        crate::portfolio::Wholly::of(card)
            .map(|w| {
                let text = if w.proven {
                    "wholly, proven".to_owned()
                } else if w.wholly {
                    "wholly".to_owned()
                } else {
                    let causes: Vec<String> =
                        w.causes.iter().map(|(c, n)| format!("{c} {n}")).collect();
                    format!("held back: {}", causes.join(", "))
                };
                ("migrated".to_owned(), text)
            })
            .into_iter()
            .collect()
    };
    // A batch from before portfolio version 2 did not record whether a run was wholly migrated.
    let (wa, wb) = (wholly(a), wholly(b));
    if !(older && wa.is_empty()) {
        maps(out, &plain(wa), &plain(wb));
    }
    maps(out, &checks(a), &checks(b));
    no_tooltips.len()
}

/// A worksheet's keys: `worksheet <name> <field>`, of kind `worksheet <field>`.
struct Field<'m> {
    map: &'m mut Keyed,
    name: &'m str,
}

impl Field<'_> {
    fn insert(&mut self, field: &str, value: String) {
        self.map.insert(
            format!("worksheet {} {field}", self.name),
            (Some(format!("worksheet {field}")), value),
        );
    }
}

/// The failed checks by subject: the key `check <gate> <mode> <subject>`, of kind
/// `check <gate> <mode>`, and the value the checks that failed on it, sorted, an accepted one
/// marked; the message is left out, since it may carry timings.
fn checks(card: &RunScorecard) -> Keyed {
    let mut by: BTreeMap<String, (String, BTreeSet<String>)> = BTreeMap::new();
    for c in &card.failed_checks {
        let kind = format!("check {}{}", label(&c.gate), mode(c.mode.as_ref()));
        let entry = by
            .entry(format!("{kind} {}", c.subject))
            .or_insert_with(|| (kind, BTreeSet::new()));
        entry.1.insert(if c.accepted.is_some() {
            format!("{} (accepted)", c.check)
        } else {
            c.check.clone()
        });
    }
    by.into_iter()
        .map(|(key, (kind, names))| {
            let names: Vec<String> = names.into_iter().collect();
            (key, (Some(kind), names.join(", ")))
        })
        .collect()
}

/// A key's kind (see [`Difference::kind`]) and value.
type Keyed = BTreeMap<String, (Option<String>, String)>;

fn maps(out: &mut Vec<Difference>, a: &Keyed, b: &Keyed) {
    let keys: BTreeSet<&String> = a.keys().chain(b.keys()).collect();
    for key in keys {
        let (x, y) = (a.get(key), b.get(key));
        let before = out.len();
        differ(out, key, x.map(|v| v.1.clone()), y.map(|v| v.1.clone()));
        if let Some(d) = out.get_mut(before) {
            d.kind = x.or(y).and_then(|v| v.0.clone());
        }
    }
}

/// Keys of their own kind: a gate, wholly migrated.
fn plain(map: BTreeMap<String, String>) -> Keyed {
    map.into_iter().map(|(k, v)| (k, (None, v))).collect()
}

fn differ(out: &mut Vec<Difference>, what: &str, earlier: Option<String>, now: Option<String>) {
    if earlier != now {
        out.push(Difference {
            what: what.to_owned(),
            earlier,
            now,
            kind: None,
        });
    }
}

fn mode(mode: Option<&rfm_ir::gates::DataMode>) -> String {
    mode.map_or_else(String::new, |m| format!(" {}", label(m)))
}

/// A value's serialized name (`passed`, `g4b`, `live`).
fn label(value: &impl Serialize) -> String {
    match serde_json::to_value(value) {
        Ok(serde_json::Value::String(s)) => s,
        Ok(other) => other.to_string(),
        Err(_) => String::new(),
    }
}

/// The comparison in short, one line per difference, for the batch's log.
#[must_use]
pub fn lines(c: &Comparison) -> Vec<String> {
    let mut lines = vec![format!(
        "compared with {}: {} of {} workbooks differ ({} differences){}",
        c.earlier,
        c.differing,
        c.compared,
        c.differences,
        c.tool
            .as_ref()
            .map_or_else(String::new, |[a, b]| format!("; tool {a} then {b}"))
    )];
    if let Some([earlier, now]) = &c.formats {
        lines.push(format!(
            "  formats differ: earlier {}, now {}; both are judged by this tool's rules from their \
             scorecards, and what one side does not record is set aside, not listed",
            earlier.text(),
            now.text()
        ));
    }
    for (what, n) in &c.set_aside {
        lines.push(format!(
            "  set aside: {what} on {n} worksheets (one side does not record them; their truth \
             and class are compared without them)"
        ));
    }
    if !c.earlier_unlisted.is_empty() {
        lines.push(format!(
            "  the earlier portfolio does not list {} workbooks its directory ran ({}): compared \
             from their scorecards (it was left by a batch run with --only)",
            c.earlier_unlisted.len(),
            c.earlier_unlisted.join(", ")
        ));
    }
    if !c.class_moves.is_empty() {
        let moves: Vec<String> = c
            .class_moves
            .iter()
            .map(|(m, n)| format!("{m} {n}"))
            .collect();
        lines.push(format!("  class moves: {}", moves.join(", ")));
    }
    // What a reader needs first: the gates that moved, then every other difference counted by
    // kind and move, the commonest first; then the list.
    for w in &c.workbooks {
        for d in w.differences.iter().filter(|d| d.what.starts_with("gate ")) {
            lines.push(format!(
                "  {} {}: {} -> {}",
                w.id,
                d.what,
                d.earlier.as_deref().unwrap_or("-"),
                d.now.as_deref().unwrap_or("-")
            ));
        }
    }
    if !c.moves.is_empty() {
        let mut moves: Vec<(&String, &usize)> = c.moves.iter().collect();
        moves.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
        lines.push("  by kind and move:".to_owned());
        lines.extend(moves.iter().map(|(m, n)| format!("    {n} {m}")));
    }
    for w in &c.workbooks {
        let inputs = match (w.same_inputs, w.inputs.is_empty()) {
            (Some(true), _) => " (same workbook, view, capture and evidence)".to_owned(),
            (_, false) => format!(" ({})", inputs_text(w)),
            (_, true) => String::new(),
        };
        lines.push(format!("  {}{inputs}:", w.id));
        for d in &w.differences {
            lines.push(format!(
                "    {}: {} -> {}",
                d.what,
                d.earlier.as_deref().unwrap_or("-"),
                d.now.as_deref().unwrap_or("-")
            ));
        }
    }
    lines
}

/// The inputs of a workbook's two runs that differ, as a phrase: `capture and evidence differ`.
#[must_use]
pub fn inputs_text(w: &WorkbookComparison) -> String {
    let (differ, unknown): (Vec<&String>, Vec<&String>) =
        w.inputs.iter().partition(|i| !i.contains(' '));
    let mut parts = Vec::new();
    if !differ.is_empty() {
        let names: Vec<&str> = differ.iter().map(|s| s.as_str()).collect();
        parts.push(format!(
            "{} {}",
            names.join(" and "),
            if names.len() == 1 {
                "differs"
            } else {
                "differ"
            }
        ));
    }
    parts.extend(unknown.iter().map(|s| (*s).clone()));
    parts.join("; ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::portfolio::{self, Row, Worksheets};
    use rfm_ir::gates::ToolIdentity;

    fn card(text: &str) -> RunScorecard {
        serde_json::from_str(text).unwrap()
    }

    fn batch(dir: &Path, cards: &[(&str, RunScorecard)]) -> Portfolio {
        let rows = cards
            .iter()
            .map(|(id, card)| {
                let relative = format!("workbooks/{id}/scorecard.json");
                util::write_json(&dir.join(&relative), card).unwrap();
                Row {
                    id: (*id).to_owned(),
                    workbook: format!("{id}.twbx"),
                    view_url: String::new(),
                    control: false,
                    workspace: None,
                    result: card.result,
                    exit: Some(1),
                    error: None,
                    reused: false,
                    seconds: 1.0,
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
                    scorecard: Some(relative),
                }
            })
            .collect();
        let tool = ToolIdentity {
            version: "0".into(),
            commit: "c".into(),
        };
        let p = portfolio::summarize(tool, "m.toml", rows);
        util::write_json(&dir.join("portfolio.json"), &p).unwrap();
        p
    }

    #[test]
    fn two_runs_of_the_same_inputs_that_disagree_are_listed_check_by_check() {
        let base = serde_json::json!({
            "version": 3,
            "tool": {"version": "0", "commit": "c"},
            "workbook": {"file": "w.twbx", "sha256": "s", "viewUrl": "https://e"},
            "passed": false, "result": "failed", "tokens": 0,
            "gates": [], "dashboards": [], "worksheets": [], "steps": [],
            "placeholders": {}, "diagnostics": {}, "artifacts": {}
        });
        let with = |checks: serde_json::Value| {
            let mut v = base.clone();
            v["failedChecks"] = checks;
            card(&v.to_string())
        };
        let ramp = serde_json::json!({
            "gate": "g4b", "mode": "live", "subject": "Overview/legend-46", "check": "legendRamp",
            "message": "the legend's ramp runs from 0 to 0"
        });
        let entries = serde_json::json!({
            "gate": "g4b", "mode": "live", "subject": "Overview/legend-48",
            "check": "legendEntries", "message": "legend shows [] (after 812 ms)"
        });
        let mut entries_later = entries.clone();
        entries_later["message"] = "legend shows [] (after 640 ms)".into();
        let missing = serde_json::json!({
            "gate": "g4b", "mode": "live", "subject": "Overview/bar-12", "check": "missing",
            "message": "not drawn"
        });
        let mut renamed = missing.clone();
        renamed["check"] = "notRendered".into();
        let one = tempfile::tempdir().unwrap();
        let two = tempfile::tempdir().unwrap();
        batch(
            one.path(),
            &[
                ("a", with(serde_json::json!([ramp, entries, missing]))),
                ("b", with(serde_json::json!([]))),
                ("gone", with(serde_json::json!([]))),
            ],
        );
        let now = batch(
            two.path(),
            &[
                ("a", with(serde_json::json!([entries_later, renamed]))),
                ("b", with(serde_json::json!([]))),
                ("new", with(serde_json::json!([]))),
            ],
        );
        let c = compare(&one.path().join("portfolio.json"), &now, two.path()).unwrap();
        assert_eq!(c.compared, 2);
        assert_eq!(
            c.differing, 1,
            "only a differs; b is the same; new and gone are not compared"
        );
        let a = &c.workbooks[0];
        assert_eq!(a.id, "a");
        assert_eq!(a.same_inputs, Some(true));
        assert_eq!(
            a.differences,
            [
                Difference {
                    what: "check g4b live Overview/bar-12".into(),
                    earlier: Some("missing".into()),
                    now: Some("notRendered".into()),
                    kind: Some("check g4b live".into()),
                },
                Difference {
                    what: "check g4b live Overview/legend-46".into(),
                    earlier: Some("legendRamp".into()),
                    now: None,
                    kind: Some("check g4b live".into()),
                }
            ],
            "a check that fails in both is not a difference, whatever its message says; one \
             renamed on its subject is one difference"
        );
        assert_eq!(
            c.moves,
            BTreeMap::from([
                ("check g4b live: legendRamp -> -".to_owned(), 1),
                ("check g4b live: missing -> notRendered".to_owned(), 1),
            ])
        );
        let ids: Vec<&str> = c.workbooks.iter().map(|w| w.id.as_str()).collect();
        assert_eq!(ids, ["a", "new", "gone"]);
        assert_eq!(
            c.workbooks[1].differences[0].now.as_deref(),
            Some("in the batch")
        );
        assert_eq!(
            c.workbooks[2].differences[0].earlier.as_deref(),
            Some("in the batch")
        );
        let text = lines(&c).join("\n");
        assert!(text.contains("1 of 2 workbooks differ"), "{text}");
        assert!(
            text.contains("Overview/legend-46: legendRamp -> -"),
            "{text}"
        );
        let by_kind = text.find("by kind and move:").unwrap();
        assert!(
            by_kind < text.find("  a (").unwrap(),
            "the counts come before the list: {text}"
        );

        // A batch run with `--only b` lists every workbook run in its directory; only b is
        // compared.
        let one_of = batch(
            two.path(),
            &[
                ("b", with(serde_json::json!([]))),
                ("new", with(serde_json::json!([]))),
            ],
        );
        let c = compare_only(
            &one.path().join("portfolio.json"),
            &one_of,
            two.path(),
            &["b".to_owned()],
        )
        .unwrap();
        assert_eq!(
            (c.compared, c.differing, c.workbooks.len()),
            (1, 0, 0),
            "a workbook the batch did not run is neither gone nor new"
        );
    }

    #[test]
    fn a_worksheet_moving_between_classes_is_counted_by_move() {
        // `unserved`: 0 none, 1 with its causes, 2 without them (an older scorecard); `tooltips`:
        // compared and agreeing (version 5), or not recorded (an older scorecard).
        let with = |g1: &str, unserved: u8, tooltips: bool| {
            let mut sheet = serde_json::json!({
                "worksheet": "S", "planned": true, "dax": true, "layer": "grammar",
                "query": "q", "g1": g1, "g4aFixture": "pass", "g4aLive": "pass",
                "liveData": "pass"
            });
            if unserved > 0 {
                sheet["module"] = "partial".into();
                sheet["unserved"] = serde_json::json!(["module:null"]);
            }
            if unserved == 1 {
                sheet["unservedCauses"] = serde_json::json!({"actionFilter": ["module:null"]});
            }
            if tooltips {
                sheet["tooltips"] = serde_json::json!({
                    "status": "agreeing", "compared": 1, "agreeing": 1, "differing": 0, "hovered": 1
                });
            }
            card(
                &serde_json::json!({
                    "version": if tooltips { 5 } else { 4 },
                    "tool": {"version": "0", "commit": "c"},
                    "workbook": {"file": "w.twbx", "sha256": "s", "viewUrl": "https://e"},
                    "passed": false, "result": "failed", "tokens": 0,
                    "gates": [], "dashboards": [], "worksheets": [sheet], "steps": [],
                    "placeholders": {}, "diagnostics": {}, "artifacts": {}
                })
                .to_string(),
            )
        };
        let one = tempfile::tempdir().unwrap();
        let two = tempfile::tempdir().unwrap();
        batch(
            one.path(),
            &[
                ("a", with("pass", 0, false)),
                ("b", with("fail", 0, false)),
                ("c", with("pass", 2, false)),
            ],
        );
        let now = batch(
            two.path(),
            &[
                ("a", with("pass", 1, true)),
                ("b", with("pass", 0, true)),
                ("c", with("pass", 1, false)),
            ],
        );
        let c = compare(&one.path().join("portfolio.json"), &now, two.path()).unwrap();
        assert!(
            c.workbooks.iter().all(|w| w.id != "c"),
            "causes one side did not record are not a difference: {:?}",
            c.workbooks
        );
        let a = c.workbooks.iter().find(|w| w.id == "a").unwrap();
        assert!(
            a.differences
                .iter()
                .any(|d| d.what == "worksheet S unserved causes"
                    && d.earlier.is_none()
                    && d.now.as_deref() == Some("actionFilter")),
            "{:?}",
            a.differences
        );
        assert_eq!(
            c.class_moves,
            BTreeMap::from([
                ("failing -> passing".to_owned(), 1),
                ("passing -> passingUnserved".to_owned(), 1),
            ]),
            "a side that records no tooltips: both classed without them"
        );
        let text = lines(&c).join("\n");
        assert!(text.contains("class moves: "), "{text}");
    }

    #[test]
    fn tableau_batches_read_scorecard_eight_and_nine_together() {
        let mut v8 = card(
            r#"{"version":8,"tool":{"version":"0","commit":"test"},
                "workbook":{"file":"toy.twbx","sha256":"s","viewUrl":"view"},
                "passed":false,"result":"failed","tokens":0,"gates":[],"dashboards":[],
                "worksheets":[{"worksheet":"S","planned":true,"dax":true,"g1":"fail"}],
                "steps":[],"placeholders":{},"diagnostics":{},"artifacts":{}}"#,
        );
        let before = tempfile::tempdir().unwrap();
        let after = tempfile::tempdir().unwrap();
        batch(before.path(), &[("toy", v8.clone())]);
        v8.version = 9;
        let now = batch(after.path(), &[("toy", v8)]);
        let compared = compare(&before.path().join("portfolio.json"), &now, after.path()).unwrap();
        assert_eq!(compared.compared, 1);
        assert!(compared.workbooks.is_empty());
        assert!(compared.class_moves.is_empty());
    }

    #[test]
    fn batches_of_two_formats_set_aside_what_the_earlier_one_does_not_record() {
        // Worksheets S (G1 passes in both) and T (G1 fails, then passes); the later scorecard
        // records tooltips that differ on S.
        let with = |version: u32, t_g1: &str| {
            let sheet = |name: &str, g1: &str| {
                let mut s = serde_json::json!({
                    "worksheet": name, "planned": true, "dax": true, "layer": "grammar",
                    "component": "Chart", "query": "q", "g1": g1, "g4aFixture": "pass",
                    "g4aLive": "pass", "liveData": "pass"
                });
                if version >= 5 {
                    s["tooltips"] = serde_json::json!({
                        "status": "differing", "compared": 2, "agreeing": 1, "differing": 1,
                        "hovered": 2
                    });
                }
                s
            };
            card(
                &serde_json::json!({
                    "version": version,
                    "tool": {"version": "0", "commit": "c"},
                    "workbook": {"file": "w.twbx", "sha256": "s", "viewUrl": "https://e"},
                    "passed": false, "result": "failed", "tokens": 0,
                    "gates": [], "dashboards": [],
                    "worksheets": [sheet("S", "pass"), sheet("T", t_g1)], "steps": [],
                    "placeholders": {}, "diagnostics": {}, "artifacts": {}
                })
                .to_string(),
            )
        };
        let one = tempfile::tempdir().unwrap();
        let two = tempfile::tempdir().unwrap();
        let mut earlier = batch(
            one.path(),
            &[("a", with(3, "fail")), ("b", with(3, "pass"))],
        );
        // The earlier portfolio was left by a batch run with `--only a`: it lists a alone.
        earlier.version = 2;
        earlier.rows.retain(|r| r.id == "a");
        util::write_json(&one.path().join("portfolio.json"), &earlier).unwrap();
        let now = batch(
            two.path(),
            &[("a", with(5, "pass")), ("b", with(5, "pass"))],
        );
        let c = compare(&one.path().join("portfolio.json"), &now, two.path()).unwrap();

        let a = c.workbooks.iter().find(|w| w.id == "a").unwrap();
        let whats: Vec<&str> = a.differences.iter().map(|d| d.what.as_str()).collect();
        assert!(
            whats.iter().all(|w| !w.starts_with("worksheet S")),
            "S differs only in what the earlier format does not record: {whats:?}"
        );
        assert!(whats.contains(&"worksheet T g1"), "{whats:?}");
        assert!(
            a.differences.iter().any(|d| d.what == "worksheet T truth"
                && d.now.as_deref() == Some("right (tooltips set aside)")),
            "{:?}",
            a.differences
        );
        assert_eq!(c.set_aside, BTreeMap::from([(TOOLTIPS.to_owned(), 4)]));
        assert_eq!(
            c.formats.as_ref().map(|[e, n]| (
                e.portfolio,
                e.scorecards.clone(),
                n.scorecards.clone()
            )),
            Some((2, vec![3], vec![5]))
        );
        assert_eq!(c.earlier_unlisted, ["b"]);
        assert_eq!(
            c.compared, 2,
            "b is compared from the run its directory holds"
        );
        assert!(
            c.workbooks.iter().all(|w| w.id != "b"),
            "b is the same, not new: {:?}",
            c.workbooks
        );
        let text = lines(&c).join("\n");
        assert!(
            text.contains(
                "formats differ: earlier portfolio version 2, scorecards version 3, now \
                 portfolio version 4, scorecards version 5"
            ),
            "{text}"
        );
        assert!(
            text.contains("set aside: tooltips on 4 worksheets"),
            "{text}"
        );
        assert!(
            text.contains("the earlier portfolio does not list 1 workbooks its directory ran (b)"),
            "{text}"
        );

        // A run of b cut off in the earlier directory since: nothing there is compared.
        util::write(
            &crate::batch::run_dir(one.path(), "b").join(crate::UNFINISHED),
            crate::UNFINISHED_TEXT.as_bytes(),
        )
        .unwrap();
        let c = compare(&one.path().join("portfolio.json"), &now, two.path()).unwrap();
        assert!(c.earlier_unlisted.is_empty());
        assert_eq!(c.compared, 1);
        assert!(c.workbooks.iter().any(|w| w.id == "b"), "{:?}", c.workbooks);
    }

    #[test]
    fn wholly_migrated_is_compared_unless_the_earlier_batch_predates_it() {
        let with = |migrated: bool| {
            let mut v = serde_json::json!({
                "version": 3,
                "tool": {"version": "0", "commit": "c"},
                "workbook": {"file": "w.twbx", "sha256": "s", "viewUrl": "https://e"},
                "passed": false, "result": "failed", "tokens": 0,
                "gates": [], "dashboards": [], "worksheets": [], "steps": [],
                "placeholders": {}, "diagnostics": {}, "artifacts": {}
            });
            if migrated {
                v["migrated"] = serde_json::json!({
                    "worksheets": [], "planned": 0, "planWorksheets": 0, "planPlanned": 0,
                    "appComplete": true
                });
            }
            card(&v.to_string())
        };
        let differs = |version: u32| {
            let one = tempfile::tempdir().unwrap();
            let two = tempfile::tempdir().unwrap();
            let mut earlier = batch(one.path(), &[("a", with(false))]);
            earlier.version = version;
            util::write_json(&one.path().join("portfolio.json"), &earlier).unwrap();
            let now = batch(two.path(), &[("a", with(true))]);
            let c = compare(&one.path().join("portfolio.json"), &now, two.path()).unwrap();
            c.workbooks
                .iter()
                .flat_map(|w| &w.differences)
                .any(|d| d.what == "migrated")
        };
        assert!(!differs(1), "a version 1 batch did not record it");
        assert!(
            differs(PORTFOLIO_VERSION),
            "a run that stopped planning the app is a difference"
        );
    }

    #[test]
    fn a_new_capture_or_evidence_is_named_as_a_changed_input() {
        let card_with = |capture: Option<&str>, evidence: Option<&str>, check: bool| {
            let mut v = serde_json::json!({
                "version": 3,
                "tool": {"version": "0", "commit": "c"},
                "workbook": {"file": "w.twbx", "sha256": "s", "viewUrl": "https://e"},
                "passed": false, "result": "failed", "tokens": 0,
                "gates": [], "dashboards": [], "worksheets": [], "steps": [],
                "placeholders": {}, "diagnostics": {}, "artifacts": {}
            });
            if let Some(c) = capture {
                v["workbook"]["captureSha256"] = c.into();
            }
            if let Some(e) = evidence {
                v["workbook"]["evidenceSha256"] = e.into();
            }
            if check {
                v["failedChecks"] = serde_json::json!([{
                    "gate": "g4c", "mode": "fixture", "subject": "D/s", "check": "axes",
                    "message": "m"
                }]);
            }
            card(&v.to_string())
        };
        let one = tempfile::tempdir().unwrap();
        let two = tempfile::tempdir().unwrap();
        batch(
            one.path(),
            &[
                ("same", card_with(Some("c"), Some("e"), false)),
                ("new", card_with(Some("c"), Some("e"), false)),
                ("old", card_with(None, None, false)),
            ],
        );
        let now = batch(
            two.path(),
            &[
                ("same", card_with(Some("c"), Some("e"), true)),
                ("new", card_with(Some("c"), Some("e2"), true)),
                ("old", card_with(Some("c"), Some("e"), true)),
            ],
        );
        let c = compare(&one.path().join("portfolio.json"), &now, two.path()).unwrap();
        let w = |id: &str| c.workbooks.iter().find(|w| w.id == id).unwrap();
        assert_eq!(
            (w("same").same_inputs, w("same").inputs.len()),
            (Some(true), 0)
        );
        assert_eq!(w("new").same_inputs, Some(false));
        assert_eq!(w("new").inputs, ["evidence"]);
        assert_eq!(
            w("old").same_inputs,
            None,
            "an earlier run that records no digest"
        );
        let text = lines(&c).join("\n");
        assert!(
            text.contains("same (same workbook, view, capture and evidence):"),
            "{text}"
        );
        assert!(text.contains("new (evidence differs):"), "{text}");
        assert!(
            text.contains("old (capture not recorded earlier; evidence not recorded earlier):"),
            "{text}"
        );
    }
}
