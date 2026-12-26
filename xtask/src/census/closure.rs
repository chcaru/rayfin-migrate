//! `cargo xtask census closure`: what keeps each workbook from wholly migrated and each app from
//! complete, at two grains, and in what order removing causes would finish them; as
//! `closure.json` and `closure.md` in the census directory. `census report` adds its summary.
//!
//! A cause at the coarse grain is a family, as the report counts it (`totals`, `filterControl`);
//! at the finest it is the plan blocker's code, construct and generalized message, or the
//! assembler's placeholder, omission or unwired control with its reason. An unwired filter
//! control whose worksheet does not plan is held by that worksheet's blockers: planning the
//! worksheet wires it.
//!
//! Before anything is written the closure reproduces the report's numbers (wholly migrated, its
//! causes, the placeholders, the complete apps) from its own reading, and fails if any differs.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use anyhow::Context as _;
use rfm_ir::app::ZoneRender;
use rfm_ir::reach::{self, Reach};
use rfm_ir::workbook::Workbook;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{census_dir, read_json, write_json};

/// Greedy steps in the order.
pub const STEPS: usize = 15;

/// What `census closure` is asked to do.
#[derive(Debug, clap::Args)]
pub struct ClosureArgs {
    /// The census directory. Default: `.rayfin-migrate/census` in the home directory. Its
    /// `report.json` must be current (`census report`).
    #[arg(long)]
    dir: Option<PathBuf>,
    /// A capture index (`{"captures": [{"censusId": …}]}`), to count the workbooks with a
    /// capture of Tableau's view.
    #[arg(long)]
    captures: Option<PathBuf>,
    /// Steps of the greedy order.
    #[arg(long, default_value_t = STEPS)]
    steps: usize,
    /// Rows per structure table in `closure.md`.
    #[arg(long, default_value_t = 40)]
    rows: usize,
    /// Sets aside the finest causes that start with this text (repeatable): they are removed
    /// from every workbook's and app's finest causes before the order and the tables are made,
    /// as when they would not occur in the portfolio a run is for. The check against the report
    /// is made before.
    #[arg(long = "set-aside")]
    set_aside: Vec<String>,
}

/// One workbook of the census.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClosureRow {
    id: String,
    app: Option<String>,
    /// Captures of Tableau's view in the index (0 without one).
    captures: usize,
    /// The assembler emitted no placeholder and no omission.
    app_complete: bool,
    app_causes: BTreeMap<String, usize>,
    app_causes_fine: BTreeMap<String, usize>,
    /// The app's query modules whose worksheet the data plan does not plan (they fail loudly).
    unplanned_app_sheets: Option<usize>,
    /// The app's worksheets ([`reach::app_worksheets`]) and how many of them plan.
    app_worksheets: Option<usize>,
    planned_app_worksheets: Option<usize>,
    wholly: bool,
    workbook_causes: BTreeMap<String, usize>,
    workbook_causes_fine: BTreeMap<String, usize>,
    /// Where each finest cause occurs: the worksheet, or the dashboard and the zone's label.
    #[serde(rename = "where")]
    places: BTreeMap<String, Vec<String>>,
}

/// One cause in the structure of the incomplete.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CauseRow {
    cause: String,
    any: usize,
    only: usize,
    one_of_two: usize,
    one_of_three: usize,
}

/// One step of the greedy order.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Step {
    step: usize,
    cause: String,
    /// Entities this step completes.
    completes: usize,
    cumulative: usize,
    /// Entities one cause from done after the step.
    now_one_away: usize,
    /// Entities still incomplete that the cause held before the step.
    holds: usize,
}

/// Distances, causes, order and commonest pairs of one grain.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Grain {
    /// Entities by how many causes keep them from done (`1` … `5`, `6+`).
    distance: BTreeMap<String, usize>,
    causes: Vec<CauseRow>,
    greedy: Vec<Step>,
    pairs: Vec<(String, usize)>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Grains {
    coarse: Grain,
    fine: Grain,
}

/// One row of a "how far converted" table.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Bin {
    bin: &'static str,
    workbooks: usize,
    /// Of them wholly migrated (share table) or with a capture (causes table).
    of_which: usize,
}

/// How far each workbook is converted.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Converted {
    app_worksheets: usize,
    planned_app_worksheets: usize,
    /// Workbooks with an app worksheet.
    measured: usize,
    /// Workbooks read with none.
    no_app_worksheet: usize,
    /// By share of app worksheets planned; `ofWhich` wholly migrated.
    by_share: Vec<Bin>,
    /// By distinct finest causes left; `ofWhich` with a capture.
    by_causes: Vec<Bin>,
}

/// The closure of a census.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Closure {
    workbooks: usize,
    complete_apps: usize,
    /// A complete app whose every query module's worksheet plans.
    complete_and_planned: usize,
    /// Query modules that fail by design in complete apps.
    unplanned_sheets_in_complete_apps: usize,
    wholly: usize,
    app: Grains,
    workbook: Grains,
    converted: Converted,
    /// Workbooks with a capture, when an index was given.
    #[serde(skip_serializing_if = "Option::is_none")]
    captured: Option<usize>,
    /// The finest causes set aside (`--set-aside`), and the workbooks not wholly migrated that
    /// held only such causes.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    set_aside: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    done_but_set_aside: Option<usize>,
    #[serde(skip)]
    rows: Vec<ClosureRow>,
}

#[derive(Debug, Deserialize)]
struct Extracted {
    workbook: Workbook,
}

/// The closure's part of `census report`: complete and planned, the finest distances and order of
/// the workbooks, how far each is converted.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClosureSummary {
    complete_apps: usize,
    complete_and_planned: usize,
    unplanned_sheets_in_complete_apps: usize,
    wholly: usize,
    /// Not wholly migrated workbooks by finest causes left (`1` … `5`, `6+`).
    distance: BTreeMap<String, usize>,
    greedy: Vec<Step>,
    converted: Converted,
    #[serde(skip)]
    pub markdown: String,
}

/// Runs the command.
pub fn closure(args: &ClosureArgs) -> anyhow::Result<()> {
    let dir = census_dir(args.dir.as_deref())?;
    let report: Value = read_json(&dir.join("report.json"))
        .context("run `census report` first: the closure checks itself against it")?;
    let captures = args.captures.clone();
    let steps = args.steps;
    let set_aside = args.set_aside.clone();
    let closure = on_big_stack(move || {
        analyse(&dir, &report, captures.as_deref(), steps, &set_aside).map(|c| (dir, c))
    })?;
    let (dir, closure) = closure?;
    write_json(
        &dir.join("closure.json"),
        &serde_json::json!({ "analysis": &closure, "rows": &closure.rows }),
    )?;
    let markdown = markdown(&closure, args.rows);
    super::write_atomically(&dir.join("closure.md"), markdown.as_bytes())?;
    print!("{markdown}");
    Ok(())
}

/// Runs `f` on a thread with room to recurse: resolving a workbook can be deep.
fn on_big_stack<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> anyhow::Result<T> {
    std::thread::Builder::new()
        .stack_size(256 * 1024 * 1024)
        .spawn(f)
        .context("cannot start the closure thread")?
        .join()
        .map_err(|_| anyhow::anyhow!("the closure panicked"))
}

/// The closure of the census in `dir`, checked against its `report` (`report.json`).
pub fn analyse(
    dir: &Path,
    report: &Value,
    captures: Option<&Path>,
    steps: usize,
    set_aside: &[String],
) -> anyhow::Result<Closure> {
    let captured: Option<BTreeMap<String, usize>> = captures
        .map(|path| -> anyhow::Result<_> {
            let index: Value = read_json(path)?;
            let mut n: BTreeMap<String, usize> = BTreeMap::new();
            for c in index["captures"].as_array().into_iter().flatten() {
                if let Some(id) = c["censusId"].as_str().filter(|s| !s.is_empty()) {
                    *n.entry(id.to_owned()).or_default() += 1;
                }
            }
            Ok(n)
        })
        .transpose()?;
    let mut fleets: Vec<PathBuf> = std::fs::read_dir(dir)
        .with_context(|| format!("cannot list {}", dir.display()))?
        .filter_map(Result::ok)
        .filter(|e| {
            e.file_name().to_str().is_some_and(|n| {
                n.strip_prefix("fleet-")
                    .is_some_and(|d| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit()))
            })
        })
        .map(|e| e.path())
        .collect();
    fleets.sort();
    let mut ids: Vec<String> = std::fs::read_dir(dir.join("runs"))
        .with_context(|| format!("cannot list the runs of {}", dir.display()))?
        .filter_map(Result::ok)
        .filter(|e| e.path().join("outcome.json").is_file())
        .filter_map(|e| e.file_name().to_str().map(str::to_owned))
        .collect();
    ids.sort();
    let mut rows = Vec::new();
    for id in &ids {
        let n = captured.as_ref().and_then(|c| c.get(id)).copied();
        rows.push(row(
            id,
            &dir.join("runs").join(id),
            &fleets,
            n.unwrap_or(0),
        )?);
    }
    check(&rows, report)?;
    let done_but_set_aside = (!set_aside.is_empty()).then(|| {
        let aside = |k: &String| set_aside.iter().any(|p| k.starts_with(p.as_str()));
        let mut n = 0;
        for r in &mut rows {
            r.app_causes_fine.retain(|k, _| !aside(k));
            let before = r.workbook_causes_fine.len();
            r.workbook_causes_fine.retain(|k, _| !aside(k));
            n += usize::from(before > 0 && r.workbook_causes_fine.is_empty());
        }
        n
    });
    let mut closure = summarize(rows, steps, captured.is_some());
    closure.set_aside = set_aside.to_vec();
    closure.done_but_set_aside = done_but_set_aside;
    Ok(closure)
}

/// A plan blocker, as `plan.json` records it.
#[derive(Debug, Clone)]
struct Blocker {
    construct: String,
    code: String,
    message: String,
}

impl Blocker {
    fn fine(&self) -> String {
        if self.code.is_empty() {
            self.construct.clone()
        } else {
            format!(
                "{} {}: {}",
                self.code,
                self.construct,
                general(&self.message)
            )
        }
    }
}

fn text<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or_default()
}

fn add(map: &mut BTreeMap<String, usize>, key: impl Into<String>, n: usize) {
    *map.entry(key.into()).or_default() += n;
}

fn at(places: &mut BTreeMap<String, Vec<String>>, key: &str, place: String) {
    let list = places.entry(key.to_owned()).or_default();
    if !list.contains(&place) {
        list.push(place);
    }
}

#[allow(clippy::too_many_lines)]
fn row(id: &str, runs: &Path, fleets: &[PathBuf], captures: usize) -> anyhow::Result<ClosureRow> {
    let extracted = read_json::<Extracted>(&runs.join("extract.json")).ok();
    let summary = read_json::<Value>(&runs.join("plan.json")).ok();
    let card = read_json::<Value>(&runs.join("assemble.json")).ok();
    let app = card.as_ref().map(|c| text(c, "app").to_owned());
    let input = match &app {
        Some(app) => fleets
            .iter()
            .map(|f| f.join("runs").join(app).join("app-input.json"))
            .find(|p| p.is_file())
            .map(|p| read_json::<Value>(&p))
            .transpose()?,
        None => None,
    };
    // The plan, per worksheet: empty when planned.
    let mut plan: BTreeMap<String, Vec<Blocker>> = BTreeMap::new();
    for sheet in summary
        .as_ref()
        .and_then(|s| s.pointer("/workbooks/0/worksheets"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let blockers = if sheet["planned"].as_bool() == Some(true) {
            Vec::new()
        } else {
            let listed: Vec<Blocker> = sheet["blockers"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|b| Blocker {
                    construct: text(b, "construct").to_owned(),
                    code: text(b, "code").to_owned(),
                    message: text(b, "message").to_owned(),
                })
                .collect();
            if listed.is_empty() {
                vec![Blocker {
                    construct: reach::NOT_PLANNED.to_owned(),
                    code: String::new(),
                    message: String::new(),
                }]
            } else {
                listed
            }
        };
        plan.insert(text(sheet, "name").to_owned(), blockers);
    }

    let mut app_coarse = BTreeMap::new();
    let mut app_fine = BTreeMap::new();
    let mut places = BTreeMap::new();
    let app_complete;
    let mut unplanned_app_sheets = None;
    if let (Some(input), Some(card)) = (&input, &card) {
        let layers: BTreeMap<&str, &str> = card["worksheets"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|w| (text(w, "worksheet"), text(w, "layer")))
            .collect();
        let sheets = input["sheets"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        for s in sheets {
            let name = text(s, "name");
            if layers.get(name) == Some(&"placeholder") {
                let mut kinds = BTreeSet::new();
                for b in s["blockers"].as_array().into_iter().flatten() {
                    let construct = text(b, "construct");
                    let key = format!("{construct}: {}", general(text(b, "detail")));
                    kinds.insert(construct.to_owned());
                    add(&mut app_fine, key.clone(), 1);
                    at(&mut places, &key, name.to_owned());
                }
                for k in kinds {
                    add(&mut app_coarse, k, 1);
                }
            }
            let mut omitted = BTreeSet::new();
            for o in s["omissions"].as_array().into_iter().flatten() {
                let construct = text(o, "construct");
                let key = fine_omission(construct, text(o, "detail"));
                omitted.insert(construct.to_owned());
                add(&mut app_fine, key.clone(), 1);
                at(&mut places, &key, name.to_owned());
            }
            for k in omitted {
                add(&mut app_coarse, k, 1);
            }
        }
        let diagnostics = input["diagnostics"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        for d in input["dashboards"].as_array().into_iter().flatten() {
            let dashboard = d["name"]
                .as_str()
                .or_else(|| d["title"].as_str())
                .unwrap_or("?");
            for o in d["omissions"].as_array().into_iter().flatten() {
                let construct = text(o, "construct");
                let key = fine_omission(construct, text(o, "detail"));
                add(&mut app_coarse, construct, 1);
                add(&mut app_fine, key.clone(), 1);
                at(&mut places, &key, dashboard.to_owned());
            }
            for z in d["zones"].as_array().into_iter().flatten() {
                let Some((construct, label)) =
                    unfinished_zone(&z["content"]).with_context(|| {
                        format!("{id}: zone {} of dashboard {dashboard}", text(z, "zone"))
                    })?
                else {
                    continue;
                };
                let keys = fine_zone(&construct, &label, diagnostics, &plan, text(z, "zone"));
                add(&mut app_coarse, construct, 1);
                for k in keys {
                    add(&mut app_fine, k.clone(), 1);
                    at(&mut places, &k, format!("{dashboard} / {label}"));
                }
            }
        }
        // The census's placeholder counts must be exactly these.
        let want: BTreeMap<String, u64> = card["placeholders"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(k, n)| (k.clone(), n.as_u64().unwrap_or(u64::MAX)))
            .collect();
        let got: BTreeMap<String, u64> = app_coarse
            .iter()
            .map(|(k, n)| (k.clone(), *n as u64))
            .collect();
        anyhow::ensure!(
            want == got,
            "{id}: the census counts placeholders {want:?} but the closure {got:?}"
        );
        app_complete = card["passed"].as_bool() == Some(true);
        anyhow::ensure!(
            app_complete == (app_coarse.is_empty() && !sheets.is_empty()),
            "{id}: passed is {app_complete} but the closure finds {got:?}"
        );
        unplanned_app_sheets = Some(
            sheets
                .iter()
                .filter(|s| plan.get(text(s, "name")).is_none_or(|b| !b.is_empty()))
                .count(),
        );
    } else {
        app_complete = false;
        add(&mut app_coarse, reach::NO_APP, 1);
        add(&mut app_fine, reach::NO_APP, 1);
    }

    // The workbook: [`reach::migrated`] at two grains.
    let mut wb_coarse = BTreeMap::new();
    let mut wb_fine = BTreeMap::new();
    let mut app_worksheets = None;
    let mut planned_app_worksheets = None;
    if let (Some(extracted), Some(_)) = (&extracted, &summary) {
        let pages: BTreeSet<&str> = card
            .as_ref()
            .and_then(|c| c["dashboards"].as_array())
            .into_iter()
            .flatten()
            .filter(|p| p["tab"].as_bool() == Some(true))
            .filter_map(|p| p["dashboard"].as_str())
            .collect();
        let model = rfm_resolve::resolve(&extracted.workbook).model;
        let sheets = reach::app_worksheets(&extracted.workbook, &model);
        app_worksheets = Some(sheets.len());
        planned_app_worksheets = Some(
            sheets
                .iter()
                .filter(|s| plan.get(&s.name).is_some_and(Vec::is_empty))
                .count(),
        );
        for s in &sheets {
            let standalone = s.reach.contains(&Reach::Tab)
                && !s.reach.contains(&Reach::Dashboard)
                && !pages.contains(s.name.as_str());
            if standalone {
                add(&mut wb_coarse, reach::STANDALONE_SHEET, 1);
                add(&mut wb_fine, reach::STANDALONE_SHEET, 1);
                at(&mut places, reach::STANDALONE_SHEET, s.name.clone());
            }
            if s.reach.contains(&Reach::Tooltip) {
                add(&mut wb_coarse, reach::VIZ_IN_TOOLTIP, 1);
                add(&mut wb_fine, reach::VIZ_IN_TOOLTIP, 1);
                at(&mut places, reach::VIZ_IN_TOOLTIP, s.name.clone());
            }
            match plan.get(&s.name) {
                Some(blockers) if !blockers.is_empty() => {
                    let families: BTreeSet<&str> = blockers
                        .iter()
                        .map(|b| reach::family(&b.construct))
                        .collect();
                    for f in families {
                        add(&mut wb_coarse, f, 1);
                    }
                    let fine: BTreeSet<String> = blockers.iter().map(Blocker::fine).collect();
                    for f in fine {
                        at(&mut places, &f, s.name.clone());
                        add(&mut wb_fine, f, 1);
                    }
                }
                Some(_) => {}
                None if standalone => {}
                None => {
                    add(&mut wb_coarse, reach::NOT_PLANNED, 1);
                    add(&mut wb_fine, reach::NOT_PLANNED, 1);
                    at(&mut places, reach::NOT_PLANNED, s.name.clone());
                }
            }
        }
        if sheets.is_empty() {
            add(&mut wb_coarse, reach::NO_WORKSHEET, 1);
            add(&mut wb_fine, reach::NO_WORKSHEET, 1);
        }
        for (k, n) in &app_coarse {
            add(&mut wb_coarse, reach::family(k), *n);
        }
        for (k, n) in &app_fine {
            add(&mut wb_fine, k.clone(), *n);
        }
    } else {
        add(&mut wb_coarse, NOT_READ, 1);
        add(&mut wb_fine, NOT_READ, 1);
    }
    Ok(ClosureRow {
        id: id.to_owned(),
        app,
        captures,
        app_complete,
        app_causes: app_coarse,
        app_causes_fine: app_fine,
        unplanned_app_sheets,
        app_worksheets,
        planned_app_worksheets,
        wholly: wb_coarse.is_empty(),
        workbook_causes: wb_coarse,
        workbook_causes_fine: wb_fine,
        places,
    })
}

/// A workbook whose extraction or plan the census did not write: the report does not count it.
const NOT_READ: &str = "notRead";

/// The finest grain the assembler records for one omission.
fn fine_omission(construct: &str, detail: &str) -> String {
    if construct == "actions" {
        // The reason code is the first parenthesized identifier outside the quoted action name
        // (names such as `Highlight 1 (generated)` carry parentheses of their own).
        if let Some(code) = parenthesized_code(&replace_spans(detail, '`', '`', "`…`")) {
            return format!("actions:{code}");
        }
    }
    format!("{construct}: {}", general(detail))
}

/// The first `(code)` or `(code:code)` whose parts are a lower-case letter then letters.
fn parenthesized_code(s: &str) -> Option<&str> {
    fn word(s: &str) -> usize {
        let mut chars = s.char_indices();
        match chars.next() {
            Some((_, c)) if c.is_ascii_lowercase() => {}
            _ => return 0,
        }
        chars
            .find(|(_, c)| !c.is_ascii_alphabetic())
            .map_or(s.len(), |(i, _)| i)
    }
    for (open, _) in s.match_indices('(') {
        let body = &s[open + 1..];
        let first = word(body);
        if first == 0 {
            continue;
        }
        let mut end = first;
        if let Some(rest) = body[first..].strip_prefix(':') {
            let second = word(rest);
            if second > 0 {
                end = first + 1 + second;
            }
        }
        if body[end..].starts_with(')') {
            return Some(&body[..end]);
        }
    }
    None
}

/// The construct and label of a dashboard zone the app has not finished, by the rule the
/// assembler's scorecard counts placeholders with ([`ZoneRender::unfinished`]), read from the
/// zone's content in the app input. Reading the content as the app input's own type keeps the
/// two counts one rule: a copy of the rule here missed the Measure Names control, which lists
/// its measures without a domain query.
fn unfinished_zone(content: &Value) -> anyhow::Result<Option<(String, String)>> {
    let zone = ZoneRender::deserialize(content).context("the zone's content is not a zone")?;
    Ok(zone
        .unfinished()
        .map(|(construct, label)| (construct.as_str().to_owned(), label)))
}

/// The finest causes of one unfinished zone. An unwired filter control says why (ASM0408,
/// matched by its zone, else its title): its filter's own reason, or its worksheet does not
/// plan, when its causes are that worksheet's plan blockers. A control the app does not draw is
/// a placeholder whose reason is the assembler's ASM0201.
fn fine_zone(
    construct: &str,
    label: &str,
    diagnostics: &[Value],
    plan: &BTreeMap<String, Vec<Blocker>>,
    zone: &str,
) -> Vec<String> {
    let diagnostic = |code: &str, also: &dyn Fn(&Value) -> bool| {
        diagnostics
            .iter()
            .find(|d| text(d, "code") == code && also(d))
    };
    match construct {
        "legend" => {
            let kind = label.split(':').next().unwrap_or_default();
            let names = if label.contains("Measure Names") {
                " (Measure Names)"
            } else {
                ""
            };
            vec![format!("legend: {kind}{names}")]
        }
        "filterControl" => {
            let title = label
                .strip_prefix("Filter: ")
                .and_then(|t| t.strip_suffix(" (drawn, not wired)"));
            let Some(title) = title else {
                let placeholder = diagnostic("ASM0201", &|d| text(d, "node") == zone);
                let why = placeholder.and_then(|d| {
                    let message = text(d, "message");
                    let line = message.rsplit('\n').next().unwrap_or(message);
                    line.split_once("is drawn as a placeholder: ")
                        .map(|(_, w)| w)
                });
                return vec![format!(
                    "filterControl: not drawn ({})",
                    why.unwrap_or("no reason recorded")
                )];
            };
            let prefix = format!("the filter control `{title}`");
            let Some(d) = diagnostic("ASM0408", &|d| text(d, "node") == zone)
                .or_else(|| diagnostic("ASM0408", &|d| text(d, "message").starts_with(&prefix)))
            else {
                return vec!["filterControl: drawn, not wired".to_owned()];
            };
            let message = text(d, "message");
            let rest = message
                .strip_prefix("the filter control `")
                .and_then(|m| m.find("` of worksheet `").map(|i| &m[i + 1..]))
                .unwrap_or(message);
            let key = rest
                .match_indices("is drawn but not wired (")
                .find_map(|(i, p)| {
                    let body = &rest[i + p.len()..];
                    let end = body
                        .find(|c: char| !(c.is_ascii_alphabetic() || c == ':'))
                        .unwrap_or(body.len());
                    (end > 0 && body[end..].starts_with(')')).then(|| &body[..end])
                })
                .unwrap_or("unknown");
            if key == "sheetUnplanned" {
                let sheet = rest
                    .strip_prefix(" of worksheet `")
                    .and_then(|r| r.split_once('`'))
                    .map(|(s, _)| s);
                if let Some(blockers) = sheet.and_then(|s| plan.get(s)).filter(|b| !b.is_empty()) {
                    let mut keys: Vec<String> = Vec::new();
                    for k in blockers.iter().map(Blocker::fine) {
                        if !keys.contains(&k) {
                            keys.push(k);
                        }
                    }
                    return keys;
                }
            }
            vec![format!("filterControl: not wired ({key})")]
        }
        "filterControlDomain" => {
            let title = label
                .strip_prefix("Filter: ")
                .and_then(|t| t.rfind(" (wired").map(|i| &t[..i]))
                .filter(|t| !t.is_empty());
            let why = title
                .and_then(|title| {
                    let quoted = format!("`{title}`");
                    diagnostic("ASM0405", &|d| text(d, "message").contains(&quoted))
                })
                .and_then(|d| {
                    text(d, "message")
                        .split("lists only the members its states name")
                        .nth(1)
                })
                .filter(|w| !w.is_empty());
            let why = why.map_or_else(
                || "no reason recorded".to_owned(),
                |w| {
                    let g = general(w);
                    g.strip_prefix(": ").map_or(g.clone(), str::to_owned)
                },
            );
            vec![format!("filterControlDomain: {why}")]
        }
        "image" | "parameterControl" => vec![construct.to_owned()],
        _ => {
            let label = ["Image", "Web page"]
                .iter()
                .find(|p| label.starts_with(&format!("{p} ")))
                .map_or_else(
                    || label.to_owned(),
                    |p| format!("{p}{}", label.find('\n').map_or("", |i| &label[i..])),
                );
            vec![format!("{construct}: {}", general(&label))]
        }
    }
}

/// Replaces quoted names, bracketed names, quoted text, ids and numbers, so that one message on
/// many workbooks counts once per kind.
fn general(s: &str) -> String {
    let s = replace_spans(s, '`', '`', "`…`");
    let s = replace_spans(&s, '[', ']', "[…]");
    let s = replace_spans(&s, '"', '"', "\"…\"");
    let s = ids(&s);
    let s = numbers(&s);
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Each `open … close` span (the first `close` after `open`) as `with`.
fn replace_spans(s: &str, open: char, close: char, with: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find(open) {
        let after = &rest[i + open.len_utf8()..];
        let Some(j) = after.find(close) else {
            break;
        };
        out.push_str(&rest[..i]);
        out.push_str(with);
        rest = &after[j + close.len_utf8()..];
    }
    out.push_str(rest);
    out
}

/// `inst:…`, `fld:…` and the like, at a word's start, as the prefix and `…`.
fn ids(s: &str) -> String {
    const PREFIXES: [&str; 7] = ["inst", "fld", "filter", "ws", "db", "usr", "action"];
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    while i < s.len() {
        let boundary = s[..i].chars().next_back().is_none_or(|c| !word(c));
        let hit = boundary
            .then(|| {
                PREFIXES.iter().find_map(|p| {
                    let rest = s[i..].strip_prefix(p)?.strip_prefix(':')?;
                    let id = rest.find(char::is_whitespace).unwrap_or(rest.len());
                    (id > 0).then_some((p, p.len() + 1 + id))
                })
            })
            .flatten();
        if let Some((p, len)) = hit {
            out.push_str(p);
            out.push_str(":…");
            i += len;
        } else {
            let c = s[i..].chars().next().unwrap_or_default();
            out.push(c);
            i += c.len_utf8();
        }
    }
    out
}

/// Each run of digits, with a decimal part, as `N`.
fn numbers(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i].is_ascii_digit() {
            while i < b.len() && b[i].is_ascii_digit() {
                i += 1;
            }
            if i + 1 < b.len() && b[i] == b'.' && b[i + 1].is_ascii_digit() {
                i += 1;
                while i < b.len() && b[i].is_ascii_digit() {
                    i += 1;
                }
            }
            out.push('N');
        } else {
            let c = s[i..].chars().next().unwrap_or_default();
            out.push(c);
            i += c.len_utf8();
        }
    }
    out
}

/// Reproduces the report's numbers from the rows, or says where they differ.
fn check(rows: &[ClosureRow], report: &Value) -> anyhow::Result<()> {
    let tally = |causes: fn(&ClosureRow) -> &BTreeMap<String, usize>| {
        let mut t: BTreeMap<String, (u64, u64)> = BTreeMap::new();
        for r in rows
            .iter()
            .filter(|r| !r.workbook_causes.contains_key(NOT_READ))
        {
            for (k, n) in causes(r) {
                let e = t.entry(k.clone()).or_default();
                e.0 += *n as u64;
                e.1 += 1;
            }
        }
        t
    };
    let reported = |pointer: &str| -> BTreeMap<String, (u64, u64)> {
        report
            .pointer(pointer)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .map(|r| {
                (
                    text(r, "key").to_owned(),
                    (
                        r["count"].as_u64().unwrap_or(0),
                        r["workbooks"].as_u64().unwrap_or(0),
                    ),
                )
            })
            .collect()
    };
    let mut differs = Vec::new();
    for (what, ours, theirs) in [
        (
            "workbook cause",
            tally(|r| &r.workbook_causes),
            reported("/migrated/causes"),
        ),
        (
            "placeholder",
            tally(|r| &r.app_causes),
            reported("/placeholders"),
        ),
    ] {
        let mut ours = ours;
        if what == "placeholder" {
            // The report counts placeholders of emitted apps only.
            ours.remove(reach::NO_APP);
        }
        for key in ours.keys().chain(theirs.keys()).collect::<BTreeSet<_>>() {
            let (a, b) = (ours.get(key), theirs.get(key));
            if a != b {
                differs.push(format!(
                    "{what} {key}: report {}, closure {}",
                    b.map_or("none".to_owned(), |(n, w)| format!("{n} in {w}")),
                    a.map_or("none".to_owned(), |(n, w)| format!("{n} in {w}"))
                ));
            }
        }
    }
    let wholly = rows.iter().filter(|r| r.wholly).count() as u64;
    if Some(wholly) != report.pointer("/migrated/wholly").and_then(Value::as_u64) {
        differs.push(format!(
            "wholly: report {}, closure {wholly}",
            report.pointer("/migrated/wholly").unwrap_or(&Value::Null)
        ));
    }
    let complete = rows.iter().filter(|r| r.app_complete).count() as u64;
    let assembled = report["stages"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|s| s["stage"] == "assemble")
        .and_then(|s| s["ok"].as_u64())
        .unwrap_or(0);
    if complete != assembled {
        differs.push(format!(
            "complete apps: report {assembled}, closure {complete}"
        ));
    }
    anyhow::ensure!(
        differs.is_empty(),
        "the closure does not reproduce the report:\n{}",
        differs.join("\n")
    );
    Ok(())
}

fn distance_key(n: usize) -> String {
    if n >= 6 {
        "6+".to_owned()
    } else {
        n.to_string()
    }
}

fn structure(sets: &[BTreeSet<String>]) -> (BTreeMap<String, usize>, Vec<CauseRow>) {
    let mut distance = BTreeMap::new();
    let mut by: BTreeMap<&str, CauseRow> = BTreeMap::new();
    for s in sets.iter().filter(|s| !s.is_empty()) {
        add(&mut distance, distance_key(s.len()), 1);
        for c in s {
            let e = by.entry(c).or_insert_with(|| CauseRow {
                cause: c.clone(),
                any: 0,
                only: 0,
                one_of_two: 0,
                one_of_three: 0,
            });
            e.any += 1;
            match s.len() {
                1 => e.only += 1,
                2 => e.one_of_two += 1,
                3 => e.one_of_three += 1,
                _ => {}
            }
        }
    }
    let mut causes: Vec<CauseRow> = by.into_values().collect();
    causes.sort_by(|a, b| {
        (b.only, b.one_of_two, b.one_of_three, b.any)
            .cmp(&(a.only, a.one_of_two, a.one_of_three, a.any))
            .then_with(|| a.cause.cmp(&b.cause))
    });
    (distance, causes)
}

/// At each step, removes the cause that completes the most entities now; ties (and steps where
/// none completes any) go to the cause that brings most within one of done, then the one in most
/// entities, then the name.
fn greedy(sets: &[BTreeSet<String>], steps: usize) -> Vec<Step> {
    let mut left: Vec<BTreeSet<String>> = sets.iter().filter(|s| !s.is_empty()).cloned().collect();
    let mut done = 0;
    let mut order = Vec::new();
    for step in 1..=steps {
        let mut score: BTreeMap<&str, (usize, usize, usize)> = BTreeMap::new();
        for s in &left {
            for c in s {
                let e = score.entry(c).or_default();
                match s.len() {
                    1 => e.0 += 1,
                    2 => e.1 += 1,
                    _ => {}
                }
                e.2 += 1;
            }
        }
        let Some((cause, (completes, _, holds))) = score
            .into_iter()
            .max_by(|(a, x), (b, y)| x.cmp(y).then_with(|| b.cmp(a)))
        else {
            break;
        };
        let cause = cause.to_owned();
        for s in &mut left {
            s.remove(&cause);
        }
        done += completes;
        order.push(Step {
            step,
            cause,
            completes,
            cumulative: done,
            now_one_away: left.iter().filter(|s| s.len() == 1).count(),
            holds,
        });
    }
    order
}

fn pairs(sets: &[BTreeSet<String>]) -> Vec<(String, usize)> {
    let mut t: BTreeMap<String, usize> = BTreeMap::new();
    for s in sets.iter().filter(|s| s.len() == 2) {
        add(&mut t, s.iter().cloned().collect::<Vec<_>>().join(" + "), 1);
    }
    let mut pairs: Vec<(String, usize)> = t.into_iter().collect();
    pairs.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    pairs
}

fn grain(sets: &[BTreeSet<String>], steps: usize) -> Grain {
    let (distance, causes) = structure(sets);
    Grain {
        distance,
        causes,
        greedy: greedy(sets, steps),
        pairs: pairs(sets),
    }
}

/// A share bin: its label, and whether `planned` of `sheets` falls in it.
type ShareBin = (&'static str, fn(usize, usize) -> bool);

const SHARE_BINS: [ShareBin; 5] = [
    ("100%", |p, s| p == s),
    ("90% to under 100%", |p, s| 10 * p >= 9 * s && p < s),
    ("75% to under 90%", |p, s| 4 * p >= 3 * s && 10 * p < 9 * s),
    ("50% to under 75%", |p, s| 2 * p >= s && 4 * p < 3 * s),
    ("under 50%", |p, s| 2 * p < s),
];

/// The bins of finest causes left.
const CAUSE_BINS: [(&str, usize, usize); 8] = [
    ("0", 0, 0),
    ("1", 1, 1),
    ("2", 2, 2),
    ("3", 3, 3),
    ("4–5", 4, 5),
    ("6–10", 6, 10),
    ("11–20", 11, 20),
    ("21 and over", 21, usize::MAX),
];

fn converted(rows: &[ClosureRow]) -> Converted {
    let measured: Vec<(&ClosureRow, usize, usize)> = rows
        .iter()
        .filter_map(|r| {
            Some((
                r,
                r.app_worksheets.filter(|n| *n > 0)?,
                r.planned_app_worksheets?,
            ))
        })
        .collect();
    let read = rows.iter().filter(|r| r.app_worksheets.is_some()).count();
    Converted {
        app_worksheets: measured.iter().map(|m| m.1).sum(),
        planned_app_worksheets: measured.iter().map(|m| m.2).sum(),
        measured: measured.len(),
        no_app_worksheet: read - measured.len(),
        by_share: SHARE_BINS
            .iter()
            .map(|(bin, within)| {
                let set: Vec<_> = measured.iter().filter(|(_, s, p)| within(*p, *s)).collect();
                Bin {
                    bin,
                    workbooks: set.len(),
                    of_which: set.iter().filter(|(r, _, _)| r.wholly).count(),
                }
            })
            .collect(),
        by_causes: CAUSE_BINS
            .iter()
            .map(|(bin, lo, hi)| {
                let set: Vec<_> = rows
                    .iter()
                    .filter(|r| (*lo..=*hi).contains(&r.workbook_causes_fine.len()))
                    .collect();
                Bin {
                    bin,
                    workbooks: set.len(),
                    of_which: set.iter().filter(|r| r.captures > 0).count(),
                }
            })
            .collect(),
    }
}

/// The cause sets of the apps (`app`) or workbooks not done, at the coarse or finest grain.
fn sets(rows: &[ClosureRow], app: bool, coarse: bool) -> Vec<BTreeSet<String>> {
    rows.iter()
        .filter_map(|r| match (app, coarse) {
            (true, true) => (!r.app_complete).then_some(&r.app_causes),
            (true, false) => (!r.app_complete).then_some(&r.app_causes_fine),
            (false, true) => (!r.wholly).then_some(&r.workbook_causes),
            (false, false) => (!r.wholly).then_some(&r.workbook_causes_fine),
        })
        .map(|m| m.keys().cloned().collect())
        .collect()
}

fn summarize(rows: Vec<ClosureRow>, steps: usize, captures: bool) -> Closure {
    let app = |coarse: bool| sets(&rows, true, coarse);
    let workbook = |coarse: bool| sets(&rows, false, coarse);
    let complete: Vec<&ClosureRow> = rows.iter().filter(|r| r.app_complete).collect();
    Closure {
        set_aside: Vec::new(),
        done_but_set_aside: None,
        workbooks: rows.len(),
        complete_apps: complete.len(),
        complete_and_planned: complete
            .iter()
            .filter(|r| r.unplanned_app_sheets == Some(0))
            .count(),
        unplanned_sheets_in_complete_apps: complete
            .iter()
            .filter_map(|r| r.unplanned_app_sheets)
            .sum(),
        wholly: rows.iter().filter(|r| r.wholly).count(),
        app: Grains {
            coarse: grain(&app(true), steps),
            fine: grain(&app(false), steps),
        },
        workbook: Grains {
            coarse: grain(&workbook(true), steps),
            fine: grain(&workbook(false), steps),
        },
        converted: converted(&rows),
        captured: captures.then(|| rows.iter().filter(|r| r.captures > 0).count()),
        rows,
    }
}

fn code(s: &str) -> String {
    format!("`{}`", s.replace('|', "\\|").replace(['\r', '\n'], " "))
}

impl Closure {
    /// What `census report` keeps of the closure.
    pub fn summary(&self) -> ClosureSummary {
        ClosureSummary {
            complete_apps: self.complete_apps,
            complete_and_planned: self.complete_and_planned,
            unplanned_sheets_in_complete_apps: self.unplanned_sheets_in_complete_apps,
            wholly: self.wholly,
            distance: self.workbook.fine.distance.clone(),
            greedy: self.workbook.fine.greedy.clone(),
            converted: self.converted.clone(),
            markdown: self.summary_markdown(),
        }
    }

    /// The distances of the not wholly migrated workbooks at the finest grain, as one line.
    fn distances(&self) -> String {
        ["1", "2", "3", "4", "5", "6+"]
            .iter()
            .map(|k| format!("{k}: {}", self.workbook.fine.distance.get(*k).unwrap_or(&0)))
            .collect::<Vec<_>>()
            .join(", ")
    }

    /// The part of `census report` that the closure writes: complete and planned, the order at the
    /// finest grain, how far converted.
    pub fn summary_markdown(&self) -> String {
        let mut s = String::new();
        let _ = writeln!(
            s,
            "- complete apps: {}, of which complete and planned (every query module's worksheet \
             plans): {}; the other {} hold {} query modules that fail by design\n\
             - wholly migrated: {} of {}\n\
             - finest causes from wholly migrated: {}",
            self.complete_apps,
            self.complete_and_planned,
            self.complete_apps - self.complete_and_planned,
            self.unplanned_sheets_in_complete_apps,
            self.wholly,
            self.workbooks,
            self.distances()
        );
        greedy_table(
            &mut s,
            "Workbooks, greedy order, finest causes",
            &self.workbook.fine.greedy,
        );
        self.converted_markdown(&mut s);
        s
    }

    fn converted_markdown(&self, s: &mut String) {
        let c = &self.converted;
        let _ = writeln!(
            s,
            "\n### How far converted\n\n{} of {} app worksheets plan, in {} workbooks with any; {} \
             read workbooks have none. A planned worksheet can still be drawn with a placeholder \
             or omission: those count as causes, not in the share.\n\n\
             | share of app worksheets planned | workbooks | of which wholly migrated |\n|---|---|---|",
            c.planned_app_worksheets, c.app_worksheets, c.measured, c.no_app_worksheet
        );
        for b in &c.by_share {
            let _ = writeln!(s, "| {} | {} | {} |", b.bin, b.workbooks, b.of_which);
        }
        let captured = self.captured.is_some();
        let _ = writeln!(
            s,
            "\n| finest causes left | workbooks |{}\n|---|---|{}",
            if captured { " with a capture |" } else { "" },
            if captured { "---|" } else { "" }
        );
        for b in &c.by_causes {
            if captured {
                let _ = writeln!(s, "| {} | {} | {} |", b.bin, b.workbooks, b.of_which);
            } else {
                let _ = writeln!(s, "| {} | {} |", b.bin, b.workbooks);
            }
        }
    }
}

fn greedy_table(s: &mut String, title: &str, steps: &[Step]) {
    let _ = writeln!(
        s,
        "\n### {title}\n\n| step | cause removed | completes | cumulative | then one cause away | \
         in how many still incomplete |\n|---|---|---|---|---|---|"
    );
    for st in steps {
        let _ = writeln!(
            s,
            "| {} | {} | {} | {} | {} | {} |",
            st.step,
            code(&st.cause),
            st.completes,
            st.cumulative,
            st.now_one_away,
            st.holds
        );
    }
}

fn markdown(c: &Closure, rows: usize) -> String {
    let mut s = String::new();
    let _ = writeln!(s, "# Census closure\n");
    let _ = writeln!(s, "- workbooks: {}", c.workbooks);
    if let Some(n) = c.captured {
        let _ = writeln!(s, "- with a capture: {n}");
    }
    if let Some(n) = c.done_but_set_aside {
        let aside: Vec<String> = c.set_aside.iter().map(|p| code(p)).collect();
        let _ = writeln!(
            s,
            "- set aside (removed from every finest cause set below): {}; {n} workbooks held \
             only such causes and count as done in the finest tables",
            aside.join(", ")
        );
    }
    s.push_str(&c.summary_markdown());
    for (who, g) in [("Apps", &c.app), ("Workbooks", &c.workbook)] {
        greedy_table(
            &mut s,
            &format!("{who}, greedy order, coarse causes"),
            &g.coarse.greedy,
        );
        if who == "Apps" {
            greedy_table(&mut s, "Apps, greedy order, finest causes", &g.fine.greedy);
        }
    }
    for (who, g) in [("Apps", &c.app), ("Workbooks", &c.workbook)] {
        for (grain, x) in [("coarse", &g.coarse), ("finest", &g.fine)] {
            let _ = writeln!(
                s,
                "\n### {who} two causes from done, the commonest pairs, {grain}\n\n| the two causes | \
                 entities |\n|---|---|"
            );
            for (pair, n) in x.pairs.iter().take(12) {
                let _ = writeln!(s, "| {} | {n} |", code(pair));
            }
        }
    }
    for (who, g) in [("Apps", &c.app), ("Workbooks", &c.workbook)] {
        for (grain, x) in [("coarse", &g.coarse), ("finest", &g.fine)] {
            let d = ["1", "2", "3", "4", "5", "6+"]
                .iter()
                .map(|k| format!("{k}: {}", x.distance.get(*k).unwrap_or(&0)))
                .collect::<Vec<_>>()
                .join(", ");
            let _ = writeln!(
                s,
                "\n### {who}, structure, {grain} causes\n\nCauses away from done: {d}.\n\n| cause | \
                 only cause | one of two | one of three | in all |\n|---|---|---|---|---|"
            );
            for r in x.causes.iter().take(rows) {
                let _ = writeln!(
                    s,
                    "| {} | {} | {} | {} | {} |",
                    code(&r.cause),
                    r.only,
                    r.one_of_two,
                    r.one_of_three,
                    r.any
                );
            }
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zone_visibility_adds_every_condition_to_the_offline_closure() {
        let temp = tempfile::tempdir().unwrap();
        let runs = temp.path();
        let fleet = runs.join("fleet");
        let app = fleet.join("runs").join("fixture");
        std::fs::create_dir_all(&app).unwrap();
        let input = serde_json::json!({
            "sheets": [{"name": "Sheet"}],
            "dashboards": [{"name": "Dashboard", "omissions": [
                {"construct": "zoneVisibility", "detail": "Opening state"},
                {"construct": "zoneVisibility", "detail": "Another condition"}
            ]}]
        });
        std::fs::write(app.join("app-input.json"), input.to_string()).unwrap();
        let card = serde_json::json!({
            "app": "fixture", "passed": false, "placeholders": {"zoneVisibility": 2}
        });
        std::fs::write(runs.join("assemble.json"), card.to_string()).unwrap();
        let closure = row("fixture", runs, &[fleet], 0).unwrap();
        assert_eq!(
            closure.app_causes,
            BTreeMap::from([("zoneVisibility".to_owned(), 2)])
        );
        assert!(!closure.app_complete);
    }

    #[test]
    fn a_message_is_generalized_as_the_census_counts_it() {
        assert_eq!(
            general("the field `Sales` [Orders] \"x y\" at ws:Sheet 1 has  12.5 and 3"),
            "the field `…` […] \"…\" at ws:… N has N and N"
        );
        assert_eq!(
            general("subws:x unclosed `quote"),
            "subws:x unclosed `quote"
        );
    }

    #[test]
    fn an_action_omission_keeps_its_reason_code_not_the_name_in_parentheses() {
        assert_eq!(
            fine_omission(
                "actions",
                "`Highlight 1 (generated)` is not wired (selectionField:absent)"
            ),
            "actions:selectionField:absent"
        );
        assert_eq!(fine_omission("legend", "2 legends"), "legend: N legends");
    }

    #[test]
    fn a_zone_is_unfinished_by_the_scorecard_s_rule_and_a_measure_names_control_is_not() {
        let control = |measures: Option<Value>| {
            let mut c = serde_json::json!({
                "kind": "filterControl",
                "input": "measureNames",
                "title": "Measures",
                "mode": "list",
                "multiple": true,
                "shown": { "kind": "members", "members": ["[ds].[sum:a:qk]"] },
                "search": false,
            });
            if let Some(m) = measures {
                c["measures"] = m;
            }
            c
        };
        let measures = serde_json::json!([
            { "id": "[ds].[sum:a:qk]", "label": "a" },
            { "id": "[ds].[sum:b:qk]", "label": "b" },
        ]);
        assert_eq!(unfinished_zone(&control(Some(measures))).unwrap(), None);
        assert_eq!(
            unfinished_zone(&control(None)).unwrap(),
            Some((
                "filterControlDomain".to_owned(),
                "Filter: Measures (wired, lists only the members its states name)".to_owned()
            ))
        );
        let mut unwired = control(None);
        unwired.as_object_mut().unwrap().remove("input");
        assert_eq!(
            unfinished_zone(&unwired).unwrap(),
            Some((
                "filterControl".to_owned(),
                "Filter: Measures (drawn, not wired)".to_owned()
            ))
        );
        let placeholder = serde_json::json!({
            "kind": "placeholder", "construct": "legend", "label": "Legend"
        });
        assert_eq!(
            unfinished_zone(&placeholder).unwrap(),
            Some(("legend".to_owned(), "Legend".to_owned()))
        );
        assert_eq!(
            unfinished_zone(&serde_json::json!({ "kind": "frame" })).unwrap(),
            None
        );
        assert!(unfinished_zone(&serde_json::json!({ "kind": "nothing" })).is_err());
    }

    #[test]
    fn the_greedy_order_takes_the_cause_that_completes_most_then_the_one_closest() {
        let sets: Vec<BTreeSet<String>> = [
            vec!["a"],
            vec!["a", "b"],
            vec!["b", "c"],
            vec!["c"],
            vec!["c"],
        ]
        .iter()
        .map(|s| s.iter().map(|c| (*c).to_owned()).collect())
        .collect();
        let order = greedy(&sets, 5);
        let causes: Vec<(&str, usize, usize)> = order
            .iter()
            .map(|s| (s.cause.as_str(), s.completes, s.cumulative))
            .collect();
        assert_eq!(causes, [("c", 2, 2), ("a", 1, 3), ("b", 2, 5)]);
        let (distance, _) = structure(&sets);
        assert_eq!(distance.get("1"), Some(&3));
        assert_eq!(distance.get("2"), Some(&2));
    }

    #[test]
    fn the_share_bins_meet_without_a_gap() {
        for sheets in 1..=40 {
            for planned in 0..=sheets {
                let hits = SHARE_BINS
                    .iter()
                    .filter(|(_, f)| f(planned, sheets))
                    .count();
                assert_eq!(hits, 1, "{planned} of {sheets}");
            }
        }
    }
}
