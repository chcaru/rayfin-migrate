//! What a worksheet's verdict was judged on, so that a truth table can say which of its rows a
//! later tool would judge on something else (`fleet truth`, `docs/spikes/waves.md`, "Stale
//! rows").
//!
//! The rules print does not cover live data, G4a, or the class derived from them.
//!
//! A row is judged on five things, each kept as a short print (the first 16 hex digits of a
//! SHA-256, as [`crate::fingerprint`] keeps its prints):
//!
//! - `query`: the worksheet's query (`queries/<slug>.dax`) and the text of every fused query it
//!   is a member of (`queries/fused/<name>.dax`), each with its line endings and its whitespace
//!   outside quotes collapsed; `none` when nothing was planned for it;
//! - `model`: the derive program of its model, each table's statement (`derive/<table>.sql`) in
//!   the plan's order, with every staged table it names replaced by `@t`;
//! - `drawn`: the library layer the app draws it with, `none` when it draws nothing;
//! - `capture`: the SHA-256 of the oracle's capture it was compared with;
//! - `rules`: the [`crate::rules::print`] of the rules of the gates that judged it (G1, the
//!   tooltips and the filter domains, each a digest of the gate's own source files made when
//!   the program was built), so that a row judged by another version of a gate is stale though
//!   its inputs are the same.
//!
//! `query` and `model` are prints of the plan a census of the run's tool makes of the workbook
//! ([`offline_prints`]: no service, the workbook's own names, no statistics, the census's
//! clock), not of what the data path sent: that is planned from the staged copy, whose column
//! names, tables and statistics a census does not have, so its texts could never be compared
//! with a census of main. A planning change that shows only on a staged copy (a shortened
//! column name, a grouping limit) is therefore not seen.
//!
//! A part that cannot be read is `unknown`. The prints cover what reaches G1 and what decides
//! whether a worksheet is ready, not the semantic model's other definitions (its measures and
//! relationships, which the queries name) nor the app's drawing beyond its layer.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use rfm_ir::gates::{RunScorecard, WorksheetScore};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::Error;
use crate::util::sha256;

/// A part that could not be read.
pub const UNKNOWN: &str = "unknown";

/// A query part with nothing planned, or a drawn part with nothing drawn.
pub const NONE: &str = "none";

/// What one truth row was judged on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Judged {
    /// The print of the worksheet's query and of the fused queries it is a member of.
    pub query: String,
    /// The print of the model's derive program.
    pub model: String,
    /// The library layer it was drawn with.
    pub drawn: String,
    /// The SHA-256 of the capture.
    pub capture: String,
    /// The print of the rules of the gates that judged it ([`crate::rules::print`] of its
    /// scorecard's [`RunScorecard::rules`]); `unknown` on a row of a scorecard that did not
    /// record them.
    #[serde(default = "unknown")]
    pub rules: String,
}

fn unknown() -> String {
    UNKNOWN.to_owned()
}

impl Judged {
    /// What a run's worksheet was judged on, from its scorecard.
    #[must_use]
    pub fn of(sheet: &WorksheetScore, card: &RunScorecard) -> Self {
        Self {
            query: sheet
                .query_print
                .clone()
                .unwrap_or_else(|| UNKNOWN.to_owned()),
            model: card
                .model_print
                .clone()
                .unwrap_or_else(|| UNKNOWN.to_owned()),
            drawn: sheet.layer.clone().unwrap_or_else(|| NONE.to_owned()),
            capture: card
                .source
                .workbook()
                .and_then(|workbook| workbook.capture_sha256.clone())
                .unwrap_or_else(|| UNKNOWN.to_owned()),
            rules: crate::rules::print(&card.rules).unwrap_or_else(unknown),
        }
    }

    /// Nothing known.
    #[must_use]
    pub fn unknown() -> Self {
        Self {
            query: unknown(),
            model: unknown(),
            drawn: unknown(),
            capture: unknown(),
            rules: unknown(),
        }
    }

    fn parts(&self) -> [(Part, &str); 5] {
        [
            (Part::Query, &self.query),
            (Part::Model, &self.model),
            (Part::Drawn, &self.drawn),
            (Part::Capture, &self.capture),
            (Part::Rules, &self.rules),
        ]
    }

    /// Whether every part is known.
    #[must_use]
    pub fn known(&self) -> bool {
        self.parts().iter().all(|(_, v)| *v != UNKNOWN)
    }

    /// Takes from `earlier` every part this lacks and it knows.
    fn keep_known(&mut self, earlier: &Self) {
        for (mine, theirs) in [
            (&mut self.query, &earlier.query),
            (&mut self.model, &earlier.model),
            (&mut self.drawn, &earlier.drawn),
            (&mut self.capture, &earlier.capture),
            (&mut self.rules, &earlier.rules),
        ] {
            if mine == UNKNOWN && theirs != UNKNOWN {
                mine.clone_from(theirs);
            }
        }
    }
}

/// One part of [`Judged`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Part {
    /// [`Judged::query`].
    Query,
    /// [`Judged::model`].
    Model,
    /// [`Judged::drawn`].
    Drawn,
    /// [`Judged::capture`].
    Capture,
    /// [`Judged::rules`].
    Rules,
}

/// A text with its line endings made LF and every run of whitespace outside a quoted span
/// (`"…"`, `'…'`, `` `…` ``, `[…]`) made one space, trimmed.
#[must_use]
pub fn normalise(text: &str) -> String {
    let text = text.replace("\r\n", "\n");
    let mut out = String::with_capacity(text.len());
    let mut close: Option<char> = None;
    let mut space = false;
    for c in text.chars() {
        if let Some(end) = close {
            out.push(c);
            if c == end {
                close = None;
            }
            continue;
        }
        if c.is_whitespace() {
            space = true;
            continue;
        }
        if space && !out.is_empty() {
            out.push(' ');
        }
        space = false;
        out.push(c);
        close = match c {
            '"' => Some('"'),
            '\'' => Some('\''),
            '`' => Some('`'),
            '[' => Some(']'),
            _ => None,
        };
    }
    out
}

fn short(text: &str) -> String {
    sha256(text.as_bytes()).chars().take(16).collect()
}

/// The print of a worksheet's query: its own text and the texts of the fused queries it is a
/// member of, in the plan's order.
#[must_use]
pub fn query_print(own: &str, fused: &[String]) -> String {
    let mut text = format!("own\n{}\n", normalise(own));
    for f in fused {
        text.push_str("fused\n");
        text.push_str(&normalise(f));
        text.push('\n');
    }
    short(&text)
}

/// The prints of one scenario's plan as a data path wrote it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PlanPrints {
    /// The model's print; `None` when a statement could not be read.
    pub model: Option<String>,
    /// Per worksheet name, its query print; `None` when it could not be read.
    pub sheets: BTreeMap<String, Option<String>>,
}

impl PlanPrints {
    /// A worksheet's query print, when known.
    #[must_use]
    pub fn query(&self, worksheet: &str) -> Option<String> {
        self.sheets.get(worksheet).cloned().flatten()
    }
}

fn read_value(path: &Path) -> Result<Option<Value>, Error> {
    match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|source| Error::Json {
                path: path.display().to_string(),
                source,
            }),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(Error::io("read", path)(error)),
    }
}

fn read_text(path: &Path) -> Option<String> {
    std::fs::read_to_string(path).ok()
}

/// Reads the prints of a plan directory as `migrate plan --out` writes it (`plan.json`,
/// `queries/`) and of its derive directory; `None` when there is no `plan.json`. A worksheet's
/// query file is named by `rfm_pipeline::run::unique_slug` in plan order; in a plan written
/// before that numbering, worksheets whose names slug alike share one file, and their prints
/// are unknown.
///
/// # Errors
///
/// [`Error`] when `plan.json` cannot be read or is not JSON.
pub fn read_plan(plan_dir: &Path, derive_dir: &Path) -> Result<Option<PlanPrints>, Error> {
    let Some(plan) = read_value(&plan_dir.join("plan.json"))? else {
        return Ok(None);
    };
    let queries = plan_dir.join("queries");
    let mut fused: Vec<(BTreeSet<&str>, Option<String>)> = Vec::new();
    for group in plan["fused"].as_array().into_iter().flatten() {
        let members = group["members"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|m| m["worksheet"].as_str())
            .collect();
        let text = group["name"]
            .as_str()
            .and_then(|n| read_text(&queries.join("fused").join(format!("{n}.dax"))));
        fused.push((members, text));
    }
    let worksheets: Vec<&Value> = plan["worksheets"]
        .as_array()
        .into_iter()
        .flatten()
        .collect();
    // Files are named as a run names them (`rfm_pipeline::run::unique_slug` in plan order). A
    // plan written before `migrate plan --out` numbered them has one file for a whole group of
    // alike names, holding the last one's text: a group with a planned member whose numbered
    // file is missing is unknown throughout.
    let mut used = BTreeSet::new();
    let named: Vec<(&Value, String, String)> = worksheets
        .into_iter()
        .map(|w| {
            let name = w["name"].as_str().unwrap_or_default();
            let slug = rfm_pipeline::run::unique_slug(name, &mut used);
            (w, rfm_plan::names::slug(name), slug)
        })
        .collect();
    let mut group_size: BTreeMap<&str, usize> = BTreeMap::new();
    for (_, plain, _) in &named {
        *group_size.entry(plain.as_str()).or_default() += 1;
    }
    let old_layout: BTreeSet<&str> = named
        .iter()
        .filter(|(w, plain, slug)| {
            group_size.get(plain.as_str()).copied().unwrap_or(0) > 1
                && !w["query"].is_null()
                && !queries.join(format!("{slug}.dax")).is_file()
        })
        .map(|(_, plain, _)| plain.as_str())
        .collect();
    let mut sheets: BTreeMap<String, Option<String>> = BTreeMap::new();
    let mut seen = BTreeSet::new();
    for (w, plain, slug) in &named {
        let name = w["name"].as_str().unwrap_or_default();
        let id = w["worksheet"].as_str().unwrap_or_default();
        let print = if w["query"].is_null() {
            Some(NONE.to_owned())
        } else if old_layout.contains(plain.as_str()) {
            None
        } else {
            read_text(&queries.join(format!("{slug}.dax"))).and_then(|own| {
                let groups: Option<Vec<String>> = fused
                    .iter()
                    .filter(|(members, _)| members.contains(id))
                    .map(|(_, text)| text.clone())
                    .collect();
                groups.map(|g| query_print(&own, &g))
            })
        };
        // Two worksheets of one name cannot be told apart by a truth row.
        let print = if seen.insert(name.to_owned()) {
            print
        } else {
            None
        };
        sheets.insert(name.to_owned(), print);
    }
    Ok(Some(PlanPrints {
        model: model_print(&plan["designs"], derive_dir),
        sheets,
    }))
}

/// The staged tables a design table names, in a fixed order: every `sourceTable`, `deltaTable`
/// and `table` it holds, at any depth.
fn staged_names(value: &Value, names: &mut Vec<String>) {
    match value {
        Value::Object(map) => {
            for (key, v) in map {
                match (key.as_str(), v.as_str()) {
                    ("sourceTable" | "deltaTable" | "table", Some(name)) => {
                        if !names.iter().any(|n| n == name) {
                            names.push(name.to_owned());
                        }
                    }
                    _ => staged_names(v, names),
                }
            }
        }
        Value::Array(items) => {
            for v in items {
                staged_names(v, names);
            }
        }
        _ => {}
    }
}

/// The print of a plan's derive program (its `designs`, each table's statement read from
/// `derive_dir`); `none` when it has no table, `None` when a statement is missing.
fn model_print(designs: &Value, derive_dir: &Path) -> Option<String> {
    let tables: Vec<&Value> = designs
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|d| d["tables"].as_array().into_iter().flatten())
        .collect();
    if tables.is_empty() {
        return Some(NONE.to_owned());
    }
    let mut names = Vec::new();
    for table in &tables {
        staged_names(table, &mut names);
    }
    let mut text = String::new();
    for table in tables {
        let name = table["name"].as_str()?;
        let mut sql = read_text(&derive_dir.join(format!("{}.sql", rfm_plan::names::slug(name))))?;
        for staged in &names {
            sql = sql.replace(&format!("`{staged}`"), "`@t`");
        }
        text.push_str(name);
        text.push('\n');
        text.push_str(&normalise(&sql));
        text.push('\n');
    }
    Some(short(&text))
}

/// The prints of the plan a census of this tool would make of a workbook: planned without a
/// service (the workbook's own names, no statistics, the clock [`rfm_pipeline::CENSUS_AS_OF`],
/// the default experiments), written into `dir` as `migrate plan --out` writes it (a previous
/// writing there replaced), and read back as a census is read.
///
/// # Errors
///
/// [`Error::Step`] when the workbook cannot be loaded or the plan cannot be written; as
/// [`read_plan`].
pub fn offline_prints(workbook: &Path, dir: &Path) -> Result<Option<PlanPrints>, Error> {
    let step = |e: rfm_pipeline::PipelineError| Error::Step(format!("the offline plan: {e}"));
    let loaded = rfm_pipeline::load(workbook).map_err(step)?;
    let names = rfm_plan::NameMap::synthetic(&loaded.workbook);
    let options = rfm_plan::PlanOptions {
        clock: rfm_plan::Clock::parse(rfm_pipeline::CENSUS_AS_OF),
        ..rfm_plan::PlanOptions::default()
    };
    let planning = rfm_plan::plan_with(
        &loaded.resolution.model,
        &names,
        &options,
        &rfm_plan::Experiments::default(),
    );
    match std::fs::remove_dir_all(dir) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(Error::io("remove", dir)(error)),
    }
    let written = rfm_pipeline::write_offline(dir, workbook, &loaded.resolution.model, &planning)
        .map_err(step)?;
    read_plan(&written, &written.join("derive"))
}

/// What a census planned and drew for one workbook (`<census>/runs/<workbook>/`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CensusWorkbook {
    /// The plan's prints; `None` when it wrote no plan.
    pub prints: Option<PlanPrints>,
    /// Per worksheet the census drew, its layer; `None` when it assembled no app.
    pub drawn: Option<BTreeMap<String, String>>,
    /// The [`crate::rules::print`] of the rules of the program that ran it (its
    /// [`crate::rules::RULES_FILE`]); `None` for a census that did not record them.
    pub rules: Option<String>,
}

/// Reads one census workbook. A census writes one plan directory per workbook
/// (`plan/<slug>/`); a worksheet two of them disagree on is unknown.
///
/// # Errors
///
/// [`Error`] when a file that exists cannot be read or is not JSON.
pub fn read_census(dir: &Path) -> Result<CensusWorkbook, Error> {
    let mut prints: Option<PlanPrints> = None;
    let plans = dir.join("plan");
    let mut subs: Vec<PathBuf> = match std::fs::read_dir(&plans) {
        Ok(entries) => entries
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(error) => return Err(Error::io("list", &plans)(error)),
    };
    subs.sort();
    for sub in subs {
        let Some(found) = read_plan(&sub, &sub.join("derive"))? else {
            continue;
        };
        prints = Some(match prints {
            None => found,
            Some(mut held) => {
                if held.model != found.model {
                    held.model = None;
                }
                for (name, print) in found.sheets {
                    held.sheets
                        .entry(name)
                        .and_modify(|p| {
                            if *p != print {
                                *p = None;
                            }
                        })
                        .or_insert(print);
                }
                held
            }
        });
    }
    let drawn = read_value(&dir.join("assemble.json"))?.map(|a| {
        a["worksheets"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|w| {
                Some((
                    w["worksheet"].as_str()?.to_owned(),
                    w["layer"].as_str().unwrap_or(NONE).to_owned(),
                ))
            })
            .collect()
    });
    let rules = read_value(&dir.join(crate::rules::RULES_FILE))?.and_then(|file| {
        let rules: BTreeMap<String, String> = serde_json::from_value(file["rules"].clone()).ok()?;
        crate::rules::print(&rules)
    });
    Ok(CensusWorkbook {
        prints,
        drawn,
        rules,
    })
}

impl CensusWorkbook {
    /// What the census would judge a worksheet on, but for its capture; `None` when the census
    /// did not plan it (a worksheet it does not know).
    #[must_use]
    pub fn judged(&self, worksheet: &str) -> Option<(String, String, String)> {
        let unknown = || UNKNOWN.to_owned();
        let query = match &self.prints {
            Some(p) => p.sheets.get(worksheet)?.clone().unwrap_or_else(unknown),
            None => unknown(),
        };
        let model = self
            .prints
            .as_ref()
            .and_then(|p| p.model.clone())
            .unwrap_or_else(unknown);
        let drawn = match &self.drawn {
            Some(d) => d.get(worksheet).cloned().unwrap_or_else(|| NONE.to_owned()),
            None => unknown(),
        };
        Some((query, model, drawn))
    }
}

/// A row's standing against what main would judge it on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Standing {
    /// Every part is known and equal: main would judge it on the same things.
    Current,
    /// A part differs: main would judge it on something else.
    Stale,
    /// No part differs, and a part is unknown on one side.
    Unknown,
    /// The census has no such worksheet (or no such workbook).
    Unmatched,
}

/// Compares what a row was judged on with what main would judge it on (`now`, its capture part
/// `None` when the capture to use is not known: not compared). Returns the standing, the parts
/// that differ and the parts that are unknown.
#[must_use]
pub fn compare(
    row: &Judged,
    now: &Judged,
    compare_capture: bool,
) -> (Standing, Vec<Part>, Vec<Part>) {
    let mut differ = Vec::new();
    let mut unknown = Vec::new();
    for ((part, was), (_, is)) in row.parts().into_iter().zip(now.parts()) {
        if part == Part::Capture && !compare_capture {
            continue;
        }
        if was == UNKNOWN || is == UNKNOWN {
            unknown.push(part);
        } else if was != is {
            differ.push(part);
        }
    }
    let standing = if !differ.is_empty() {
        Standing::Stale
    } else if !unknown.is_empty() {
        Standing::Unknown
    } else {
        Standing::Current
    };
    (standing, differ, unknown)
}

/// A census workbook directory's key, as a truth row's workbook id is matched with it: lower
/// case, letters and digits only.
#[must_use]
pub fn key(name: &str) -> String {
    name.chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// One row of a stale list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StaleSheet {
    /// The worksheet.
    pub worksheet: String,
    /// Whether the row is ready.
    pub ready: bool,
    /// Its standing.
    pub standing: Standing,
    /// The parts that differ.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub differ: Vec<Part>,
    /// The parts unknown on either side.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub unknown: Vec<Part>,
}

/// One workbook of a stale list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StaleWorkbook {
    /// The truth rows' workbook id.
    pub workbook_id: String,
    /// The census directory it matched, when it matched one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub census: Option<String>,
    /// Its rows.
    pub rows: usize,
    /// Its ready rows.
    pub ready: usize,
    /// Its rows by standing.
    pub standing: BTreeMap<Standing, usize>,
    /// Its rows that are not current.
    pub sheets: Vec<StaleSheet>,
}

/// A truth table's rows against a census of main (`fleet truth --stale`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StaleReport {
    /// Rows read.
    pub rows: usize,
    /// Rows by standing.
    pub standing: BTreeMap<Standing, usize>,
    /// Rows by a part that differs (a row is under each part that differs).
    pub differ: BTreeMap<Part, usize>,
    /// Rows by a part that is unknown.
    pub unknown: BTreeMap<Part, usize>,
    /// Whether captures were compared.
    pub captures_compared: bool,
    /// The workbooks with a row that is not current: the rerun list, the most ready rows first.
    pub rerun: Vec<StaleWorkbook>,
    /// Workbooks every row of which is current.
    pub current: usize,
}

/// The rows of a truth file: an array of rows, or an object with `rows` (`truth.json`).
#[must_use]
pub fn rows_of(truth: &Value) -> Vec<&Value> {
    let rows = truth.as_array().or_else(|| truth["rows"].as_array());
    rows.into_iter().flatten().collect()
}

fn row_id(row: &Value) -> &str {
    row["workbookId"]
        .as_str()
        .or_else(|| row["workbook"].as_str())
        .unwrap_or_default()
}

fn row_judged(row: &Value) -> Judged {
    serde_json::from_value(row["judged"].clone()).unwrap_or_else(|_| Judged::unknown())
}

/// The census directory of a truth row's workbook: the one whose [`key`] is the row's, else the
/// one whose key starts with it when exactly one does.
fn census_dir<'a>(dirs: &'a [(String, String)], id: &str) -> Option<&'a str> {
    let k = key(id);
    if let Some((name, _)) = dirs.iter().find(|(_, d)| *d == k) {
        return Some(name);
    }
    let mut prefixed = dirs.iter().filter(|(_, d)| d.starts_with(&k));
    match (prefixed.next(), prefixed.next()) {
        (Some((name, _)), None) if !k.is_empty() => Some(name),
        _ => None,
    }
}

/// Compares every row of a truth file with a census of main (`<census>/runs`), and, with
/// `captures` (directories holding `<workbook>.json`), each row's capture with the one a rerun
/// would use.
///
/// # Errors
///
/// [`Error`] when the census cannot be listed or one of its files cannot be read.
pub fn stale(truth: &Value, census: &Path, captures: &[PathBuf]) -> Result<StaleReport, Error> {
    let dirs = census_dirs(census)?;
    let mut workbooks: BTreeMap<String, StaleWorkbook> = BTreeMap::new();
    let mut read: BTreeMap<String, CensusWorkbook> = BTreeMap::new();
    let mut capture_of: BTreeMap<String, Option<String>> = BTreeMap::new();
    let mut report = StaleReport {
        rows: 0,
        standing: BTreeMap::new(),
        differ: BTreeMap::new(),
        unknown: BTreeMap::new(),
        captures_compared: !captures.is_empty(),
        rerun: Vec::new(),
        current: 0,
    };
    for row in rows_of(truth) {
        report.rows += 1;
        let id = row_id(row).to_owned();
        let worksheet = row["worksheet"].as_str().unwrap_or_default().to_owned();
        let ready = row["ready"].as_bool().unwrap_or(false);
        let dir = census_dir(&dirs, &id).map(str::to_owned);
        let entry = workbooks
            .entry(id.clone())
            .or_insert_with(|| StaleWorkbook {
                workbook_id: id.clone(),
                census: dir.clone(),
                rows: 0,
                ready: 0,
                standing: BTreeMap::new(),
                sheets: Vec::new(),
            });
        entry.rows += 1;
        entry.ready += usize::from(ready);
        let was = row_judged(row);
        let now = match &dir {
            Some(d) => {
                if !read.contains_key(d) {
                    read.insert(d.clone(), read_census(&census.join(d))?);
                }
                read.get(d).and_then(|c| {
                    let rules = c.rules.clone().unwrap_or_else(unknown);
                    c.judged(&worksheet).map(|j| (j, rules))
                })
            }
            None => None,
        };
        let (standing, differ, unknown) = match now {
            None => (Standing::Unmatched, Vec::new(), Vec::new()),
            Some(((query, model, drawn), rules)) => {
                let capture = if captures.is_empty() {
                    None
                } else {
                    let wb = row["workbook"].as_str().unwrap_or_default().to_owned();
                    capture_of
                        .entry(wb.clone())
                        .or_insert_with(|| capture_sha(captures, &[&wb, &id]))
                        .clone()
                };
                let now = Judged {
                    query,
                    model,
                    drawn,
                    capture: capture.clone().unwrap_or_else(|| UNKNOWN.to_owned()),
                    rules,
                };
                compare(&was, &now, capture.is_some())
            }
        };
        *report.standing.entry(standing).or_default() += 1;
        *entry.standing.entry(standing).or_default() += 1;
        for p in &differ {
            *report.differ.entry(*p).or_default() += 1;
        }
        for p in &unknown {
            *report.unknown.entry(*p).or_default() += 1;
        }
        if standing != Standing::Current {
            entry.sheets.push(StaleSheet {
                worksheet,
                ready,
                standing,
                differ,
                unknown,
            });
        }
    }
    let (rerun, current): (Vec<StaleWorkbook>, Vec<StaleWorkbook>) =
        workbooks.into_values().partition(|w| !w.sheets.is_empty());
    report.current = current.len();
    report.rerun = rerun;
    report.rerun.sort_by(|a, b| {
        b.ready
            .cmp(&a.ready)
            .then_with(|| a.workbook_id.cmp(&b.workbook_id))
    });
    Ok(report)
}

/// The SHA-256 of the first `<name>.json` found in the capture directories.
fn capture_sha(captures: &[PathBuf], names: &[&str]) -> Option<String> {
    captures
        .iter()
        .flat_map(|dir| names.iter().map(move |n| dir.join(format!("{n}.json"))))
        .find_map(|path| std::fs::read(path).ok())
        .map(|bytes| sha256(&bytes))
}

/// What filling a truth file found.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Filled {
    /// Rows read.
    pub rows: usize,
    /// Rows that already said what they were judged on, kept.
    pub kept: usize,
    /// Rows filled with every part known.
    pub known: usize,
    /// Rows filled with a part unknown, by the part (a row is under each part it lacks).
    pub unknown: BTreeMap<Part, usize>,
    /// Rows whose run directory was not found (their capture unknown).
    pub no_run: usize,
    /// Rows whose query and model were taken from the census of their tool.
    pub from_census: usize,
}
/// What finding a row's run directory reads of a scorecard: its workbook file's stem, its
/// view's workbook and its worksheets ([`key`]s, but for the worksheets).
struct Card {
    stem: String,
    view: String,
    worksheets: BTreeSet<String>,
}

impl Card {
    fn of(card: &Value) -> Self {
        let stem = card["workbook"]["file"]
            .as_str()
            .and_then(|f| Path::new(f).file_stem())
            .map(|s| key(&s.to_string_lossy()))
            .unwrap_or_default();
        // `…/views/<workbook>/<view>…`
        let view = card["workbook"]["viewUrl"]
            .as_str()
            .and_then(|u| u.split("/views/").nth(1))
            .and_then(|rest| rest.split('/').next())
            .map(key)
            .unwrap_or_default();
        let worksheets = card["worksheets"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|w| w["worksheet"].as_str().map(str::to_owned))
            .collect();
        Self {
            stem,
            view,
            worksheets,
        }
    }
}

/// The directory of a row's workbook in its run (`run`, relative to `root`): `<run>/workbooks/
/// <workbook>` or `<run>/run/workbooks/<workbook>`, else the workbook directory of that run
/// whose scorecard names the row's workbook file, or whose view's workbook is the row's, or the
/// only one that has the row's worksheet, else `<run>` itself when it is a `migrate data` output
/// directory.
fn run_dir(
    root: &Path,
    row: &Value,
    cards: &mut BTreeMap<PathBuf, Option<Card>>,
) -> Option<PathBuf> {
    let run = root.join(row["run"].as_str()?);
    let wb = row["workbook"].as_str().unwrap_or_default();
    let bases = [run.join("workbooks"), run.join("run").join("workbooks")];
    if let Some(found) = bases
        .iter()
        .map(|b| b.join(wb))
        .find(|d| !wb.is_empty() && d.join("scorecard.json").is_file())
    {
        return Some(found);
    }
    let id = key(row["workbookId"].as_str().unwrap_or(wb));
    let worksheet = row["worksheet"].as_str().unwrap_or_default();
    // A run whose manifest gave the workbook another id: the directory whose scorecard names
    // the workbook's file, else whose view's workbook is it, else the one directory of the run
    // with the worksheet.
    let (mut by_view, mut by_sheet) = (Vec::new(), Vec::new());
    for base in bases.iter().filter(|_| !id.is_empty()) {
        let Ok(entries) = std::fs::read_dir(base) else {
            continue;
        };
        let mut dirs: Vec<PathBuf> = entries.filter_map(Result::ok).map(|e| e.path()).collect();
        dirs.sort();
        for dir in dirs {
            let card = cards
                .entry(dir.join("scorecard.json"))
                .or_insert_with_key(|path| read_value(path).ok().flatten().map(|c| Card::of(&c)));
            let Some(card) = card else {
                continue;
            };
            if card.stem == id {
                return Some(dir);
            }
            if card.view == id {
                by_view.push(dir.clone());
            }
            if card.worksheets.contains(worksheet) {
                by_sheet.push(dir);
            }
        }
    }
    for found in [by_view, by_sheet] {
        if let [dir] = found.as_slice() {
            return Some(dir.clone());
        }
    }
    run.join("scenarios")
        .join("default")
        .join("plan.json")
        .is_file()
        .then_some(run)
}

/// The workbook directories of a census (`<census>/runs`), each with its [`key`], sorted.
fn census_dirs(census: &Path) -> Result<Vec<(String, String)>, Error> {
    let mut dirs: Vec<(String, String)> = std::fs::read_dir(census)
        .map_err(Error::io("list", census))?
        .filter_map(Result::ok)
        .filter(|e| e.path().is_dir())
        .map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let k = key(&name);
            (name, k)
        })
        .collect();
    dirs.sort();
    Ok(dirs)
}

/// Fills `judged` in every row of a truth file that lacks it. `drawn` is the row's layer and
/// `capture` its run's (`run`, relative to `root`), `rules` its run's scorecard's. `query` and
/// `model` are the run's scorecard's prints when it has them, else, when `censuses` (tool →
/// `<census>/runs`) holds the row's `tool`, that census's: it planned the workbook as the run's
/// own offline plan would have ([`offline_prints`]); so are `rules` when the scorecard did not
/// record them (the census's [`crate::rules::RULES_FILE`]: the same program). Otherwise they are
/// unknown. A row that already has `judged` with every part known is kept as it is; one with a
/// part unknown keeps the parts it knew.
///
/// # Errors
///
/// [`Error`] when a file that exists cannot be read or is not JSON, or a census cannot be
/// listed.
pub fn fill(
    truth: &mut Value,
    root: &Path,
    censuses: &BTreeMap<String, PathBuf>,
) -> Result<Filled, Error> {
    let rows = match truth {
        Value::Array(rows) => rows,
        Value::Object(map) => match map.get_mut("rows") {
            Some(Value::Array(rows)) => rows,
            _ => return Ok(Filled::default()),
        },
        _ => return Ok(Filled::default()),
    };
    let mut filled = Filled::default();
    let mut runs: BTreeMap<PathBuf, Option<Value>> = BTreeMap::new();
    let mut cards: BTreeMap<PathBuf, Option<Card>> = BTreeMap::new();
    let mut listed: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new();
    let mut read: BTreeMap<PathBuf, CensusWorkbook> = BTreeMap::new();
    for row in rows.iter_mut() {
        filled.rows += 1;
        if row.get("judged").is_some() && row_judged(row).known() {
            filled.kept += 1;
            continue;
        }
        let worksheet = row["worksheet"].as_str().unwrap_or_default().to_owned();
        let drawn = row["layer"].as_str().unwrap_or(NONE).to_owned();
        let card = match run_dir(root, row, &mut cards) {
            None => {
                filled.no_run += 1;
                None
            }
            Some(dir) => {
                if !runs.contains_key(&dir) {
                    runs.insert(dir.clone(), read_value(&dir.join("scorecard.json"))?);
                }
                runs.get(&dir).cloned().flatten()
            }
        };
        let sheet = card.as_ref().and_then(|c| {
            c["worksheets"]
                .as_array()?
                .iter()
                .find(|w| w["worksheet"].as_str() == Some(worksheet.as_str()))
        });
        let mut query = sheet.and_then(|s| s["queryPrint"].as_str().map(str::to_owned));
        let mut model = card
            .as_ref()
            .and_then(|c| c["modelPrint"].as_str().map(str::to_owned));
        let capture = card
            .as_ref()
            .and_then(|c| c["workbook"]["captureSha256"].as_str().map(str::to_owned));
        let mut rules = card.as_ref().and_then(|c| {
            let rules: BTreeMap<String, String> =
                serde_json::from_value(c["rules"].clone()).ok()?;
            crate::rules::print(&rules)
        });
        let tool = row["tool"].as_str().unwrap_or_default();
        let lacking = (query.is_none() && model.is_none()) || rules.is_none();
        if let (true, Some(census)) = (lacking, censuses.get(tool)) {
            if !listed.contains_key(tool) {
                listed.insert(tool.to_owned(), census_dirs(census)?);
            }
            let dirs = listed.get(tool).map(Vec::as_slice).unwrap_or_default();
            if let Some(dir) = census_dir(dirs, row_id(row)).map(|d| census.join(d)) {
                if !read.contains_key(&dir) {
                    read.insert(dir.clone(), read_census(&dir)?);
                }
                let found = read.get(&dir);
                if rules.is_none() {
                    rules = found.and_then(|c| c.rules.clone());
                }
                if query.is_none()
                    && model.is_none()
                    && let Some((q, m, _)) = found.and_then(|c| c.judged(&worksheet))
                {
                    filled.from_census += 1;
                    query = Some(q);
                    model = Some(m);
                }
            }
        }
        let mut judged = Judged {
            query: query.unwrap_or_else(unknown),
            model: model.unwrap_or_else(unknown),
            drawn,
            capture: capture.unwrap_or_else(unknown),
            rules: rules.unwrap_or_else(unknown),
        };
        // A part the row already knew is kept: a row filled before the rules were recorded
        // keeps the prints it was filled with.
        if row.get("judged").is_some() {
            judged.keep_known(&row_judged(row));
        }
        if judged.known() {
            filled.known += 1;
        }
        for (part, v) in judged.parts() {
            if v == UNKNOWN {
                *filled.unknown.entry(part).or_default() += 1;
            }
        }
        if let Value::Object(map) = row {
            let value = serde_json::to_value(&judged).map_err(|source| Error::Json {
                path: "judged".to_owned(),
                source,
            })?;
            map.insert("judged".to_owned(), value);
        }
    }
    Ok(filled)
}
#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    /// A plan directory with two worksheets (one planned, one fused with it), one unplanned,
    /// and two derive tables reading `staged` and `other` (an offline census stages both as
    /// `extract`).
    fn plan_dir(dir: &Path, (staged, other): (&str, &str), dax: &str, crlf: bool) {
        let plan = serde_json::json!({
            "workbook": "wb:x",
            "designs": [{"datasource": "d", "tables": [
                {"name": "Orders", "sourceTable": staged, "deltaTable": format!("{staged}_model"), "columns": []},
                {"name": "Targets", "sourceTable": other, "deltaTable": format!("{other}_model"), "columns": []}
            ]}],
            "worksheets": [
                {"worksheet": "ws:A", "name": "Sales by Region", "query": {"kind": "q"}},
                {"worksheet": "ws:B", "name": "Blocked", "blockers": []},
                {"worksheet": "ws:C", "name": "Kpi", "query": {"kind": "q"}},
            ],
            "fused": [{"name": "fused-1", "dashboard": "db:D", "members": [{"worksheet": "ws:A"}, {"worksheet": "ws:C"}]}],
        });
        write(&dir.join("plan.json"), &plan.to_string());
        let eol = if crlf { "\r\n" } else { "\n" };
        write(
            &dir.join("queries").join("sales_by_region.dax"),
            &format!("EVALUATE{eol}  SUMMARIZECOLUMNS('Orders'[Region],  \"a  b\", 1){eol}"),
        );
        write(&dir.join("queries").join("kpi.dax"), dax);
        write(
            &dir.join("queries").join("fused").join("fused-1.dax"),
            "EVALUATE ROW(\"x\", 1)",
        );
        write(
            &dir.join("derive").join("orders.sql"),
            &format!("SELECT{eol}    CAST(`region` AS STRING) AS `region`{eol}FROM `{staged}`"),
        );
        write(
            &dir.join("derive").join("targets.sql"),
            &format!(
                "SELECT `goal` FROM `{other}` WHERE `region` IN (SELECT `region` FROM `{staged}`)"
            ),
        );
    }

    #[test]
    fn normalise_collapses_whitespace_outside_quotes_only() {
        assert_eq!(
            normalise("EVALUATE\r\n   ROW( \"a  b\" ,\t'T  1'[c  d] )\n"),
            "EVALUATE ROW( \"a  b\" , 'T  1'[c  d] )"
        );
        assert_ne!(normalise("\"a b\""), normalise("\"a  b\""));
    }

    #[test]
    fn staged_table_names_do_not_change_the_prints() {
        let tmp = tempfile::tempdir().unwrap();
        let run = tmp.path().join("run");
        plan_dir(
            &run,
            ("rfm_waves_x_a_extract", "rfm_waves_x_b_extract"),
            "EVALUATE ROW(\"k\", 1)",
            true,
        );
        let census = tmp.path().join("census");
        plan_dir(
            &census,
            ("extract", "extract"),
            "EVALUATE ROW(\"k\", 1)",
            false,
        );
        let r = read_plan(&run, &run.join("derive")).unwrap().unwrap();
        let c = read_plan(&census, &census.join("derive")).unwrap().unwrap();
        assert_eq!(r, c);
        assert_eq!(r.query("Blocked").as_deref(), Some(NONE));
        assert!(r.query("Sales by Region").is_some_and(|p| p.len() == 16));
        assert!(r.model.as_ref().is_some_and(|p| p.len() == 16));
    }

    #[test]
    fn a_runs_offline_prints_are_its_censuss() {
        let workbook =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../corpus/conformance/Filters.twb");
        let tmp = tempfile::tempdir().unwrap();
        let a = offline_prints(&workbook, &tmp.path().join("a"))
            .unwrap()
            .unwrap();
        // Written again over a previous writing, it prints alike.
        let again = offline_prints(&workbook, &tmp.path().join("a"))
            .unwrap()
            .unwrap();
        assert_eq!(a, again);
        assert!(a.model.as_ref().is_some_and(|p| p.len() == 16));
        assert!(a.sheets.values().flatten().any(|p| p.len() == 16));
        // A census of the same tool: `migrate plan --out <runs>/<workbook>/plan`.
        let census = tmp.path().join("runs").join("Filters");
        std::fs::create_dir_all(&census).unwrap();
        std::fs::rename(tmp.path().join("a"), census.join("plan")).unwrap();
        assert_eq!(read_census(&census).unwrap().prints, Some(a));
    }
    #[test]
    fn a_changed_query_or_fused_member_changes_the_print() {
        let tmp = tempfile::tempdir().unwrap();
        let a = tmp.path().join("a");
        plan_dir(&a, ("s", "t"), "EVALUATE ROW(\"k\", 1)", false);
        let b = tmp.path().join("b");
        plan_dir(&b, ("s", "t"), "EVALUATE ROW(\"k\", 2)", false);
        let a = read_plan(&a, &a.join("derive")).unwrap().unwrap();
        let mut b_prints = read_plan(&b, &b.join("derive")).unwrap().unwrap();
        assert_ne!(a.query("Kpi"), b_prints.query("Kpi"));
        assert_eq!(
            a.query("Sales by Region"),
            b_prints.query("Sales by Region")
        );
        write(
            &b.join("queries").join("fused").join("fused-1.dax"),
            "EVALUATE ROW(\"y\", 1)",
        );
        b_prints = read_plan(&b, &b.join("derive")).unwrap().unwrap();
        assert_ne!(
            a.query("Sales by Region"),
            b_prints.query("Sales by Region")
        );
        assert_eq!(a.model, b_prints.model);
    }

    #[test]
    fn worksheets_whose_names_slug_alike_are_numbered_as_a_run_numbers_them() {
        // Two synthetic worksheet names that slug alike ("Top 3" and "Top 3!"): the offline
        // plan writes one file each, numbered in plan order, and both are read back.
        let source =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../corpus/conformance/Filters.twb");
        let text = std::fs::read_to_string(source).unwrap();
        assert_eq!(text.matches("'Top 3 in a context'").count(), 3);
        let tmp = tempfile::tempdir().unwrap();
        let workbook = tmp.path().join("Alike.twb");
        write(&workbook, &text.replace("'Top 3 in a context'", "'Top 3!'"));
        let p = offline_prints(&workbook, &tmp.path().join("plan"))
            .unwrap()
            .unwrap();
        let queries = tmp.path().join("plan").join("alike").join("queries");
        let first = std::fs::read_to_string(queries.join("top_3.dax")).unwrap();
        let second = std::fs::read_to_string(queries.join("top_3_2.dax")).unwrap();
        assert_ne!(first, second);
        let (a, b) = (p.query("Top 3").unwrap(), p.query("Top 3!").unwrap());
        assert_ne!(a, b);

        // A plan written before the numbering holds one file for both: unknown for both.
        std::fs::remove_file(queries.join("top_3_2.dax")).unwrap();
        let dir = tmp.path().join("plan").join("alike");
        let old = read_plan(&dir, &dir.join("derive")).unwrap().unwrap();
        assert_eq!(old.sheets.get("Top 3"), Some(&None));
        assert_eq!(old.sheets.get("Top 3!"), Some(&None));
        assert_eq!(
            old.query("Top 3 then a dimension filter"),
            p.query("Top 3 then a dimension filter")
        );
    }

    #[test]
    fn a_missing_file_or_a_census_slug_collision_is_unknown() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("p");
        plan_dir(&dir, ("s", "t"), "EVALUATE 1", false);
        std::fs::remove_file(dir.join("queries").join("kpi.dax")).unwrap();
        std::fs::remove_file(dir.join("derive").join("orders.sql")).unwrap();
        let p = read_plan(&dir, &dir.join("derive")).unwrap().unwrap();
        assert_eq!(p.sheets.get("Kpi"), Some(&None));
        assert_eq!(p.model, None);

        let mut plan: Value =
            serde_json::from_str(&std::fs::read_to_string(dir.join("plan.json")).unwrap()).unwrap();
        plan["worksheets"][2]["name"] = Value::from("Sales by region!");
        write(&dir.join("plan.json"), &plan.to_string());
        let census = read_plan(&dir, &dir.join("derive")).unwrap().unwrap();
        assert_eq!(census.sheets.get("Sales by Region"), Some(&None));
    }

    fn judged(query: &str, model: &str, drawn: &str, capture: &str) -> Judged {
        Judged {
            query: query.to_owned(),
            model: model.to_owned(),
            drawn: drawn.to_owned(),
            capture: capture.to_owned(),
            rules: "r1".to_owned(),
        }
    }

    /// A census's `rules.json` with one digest for G1.
    fn rules_file(dir: &Path, g1: &str) {
        let rules = BTreeMap::from([("g1".to_owned(), g1.to_owned())]);
        let file = crate::rules::RulesFile {
            version: crate::rules::RULES_FILE_VERSION,
            print: crate::rules::print(&rules).unwrap(),
            rules,
        };
        write(
            &dir.join(crate::rules::RULES_FILE),
            &serde_json::to_string(&file).unwrap(),
        );
    }

    #[test]
    fn compare_says_stale_before_unknown() {
        let row = judged("q1", "m1", "grammar", "c1");
        assert_eq!(compare(&row, &row, true).0, Standing::Current);
        let (s, differ, _) = compare(&row, &judged("q2", "m1", "grammar", "c9"), false);
        assert_eq!((s, differ), (Standing::Stale, vec![Part::Query]));
        let (s, _, unknown) = compare(&row, &judged("q1", UNKNOWN, "grammar", "c1"), true);
        assert_eq!((s, unknown), (Standing::Unknown, vec![Part::Model]));
        let (s, differ, unknown) = compare(&row, &judged(UNKNOWN, "m1", NONE, "c1"), true);
        assert_eq!(
            (s, differ, unknown),
            (Standing::Stale, vec![Part::Drawn], vec![Part::Query])
        );
    }

    #[test]
    fn a_row_judged_by_other_rules_is_stale_and_by_unrecorded_ones_unknown() {
        let row = judged("q1", "m1", "grammar", "c1");
        let mut now = row.clone();
        assert_eq!(compare(&row, &now, true).0, Standing::Current);
        now.rules = "r2".to_owned();
        let (s, differ, _) = compare(&row, &now, true);
        assert_eq!((s, differ), (Standing::Stale, vec![Part::Rules]));
        now.rules = UNKNOWN.to_owned();
        let (s, _, unknown) = compare(&row, &now, true);
        assert_eq!((s, unknown), (Standing::Unknown, vec![Part::Rules]));
        // A row written before the rules were recorded reads as judged by unknown rules.
        let old: Judged = serde_json::from_value(serde_json::json!({
            "query": "q1", "model": "m1", "drawn": "grammar", "capture": "c1"
        }))
        .unwrap();
        assert_eq!(old.rules, UNKNOWN);
        assert!(!old.known());
    }

    #[test]
    fn fill_then_stale_lists_only_what_main_would_judge_differently() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("waves");
        write(
            &root
                .join("w1")
                .join("workbooks")
                .join("x")
                .join("scorecard.json"),
            r#"{"workbook": {"file": "X Book.twbx", "captureSha256": "cap"}, "worksheets": []}"#,
        );
        let census = |name: &str, dax: &str, g1: &str| {
            let cw = tmp.path().join(name).join("X-Book");
            plan_dir(
                &cw.join("plan").join("x_book"),
                ("extract", "extract"),
                dax,
                false,
            );
            write(
                &cw.join("assemble.json"),
                r#"{"worksheets": [{"worksheet": "Sales by Region", "layer": "grammar"}, {"worksheet": "Kpi", "layer": "composite"}]}"#,
            );
            rules_file(&cw, g1);
            tmp.path().join(name)
        };
        // The census of the rows' tool, and one of main, which plans `Kpi` otherwise.
        let old = census("old", "EVALUATE ROW(\"k\", 1)", "g1-a");
        let main = census("main", "EVALUATE ROW(\"k\", 2)", "g1-a");
        let row = |ws: &str, layer: Option<&str>| serde_json::json!({"workbook": "x", "workbookId": "X Book", "worksheet": ws, "run": "w1", "tool": "t1", "ready": true, "layer": layer});
        let mut truth = Value::Array(vec![
            row("Sales by Region", Some("grammar")),
            row("Kpi", Some("composite")),
            row("Blocked", None),
            row("Gone", None),
            serde_json::json!({"workbook": "y", "workbookId": "Other", "worksheet": "A", "run": "w9", "tool": "t1", "ready": false}),
            // Run under another manifest id, its workbook copied as `workbook.twbx`: found by
            // its view; its scorecard has its prints.
            serde_json::json!({"workbook": "renamed", "workbookId": "alias-book", "worksheet": "A", "run": "w1", "tool": "t2", "ready": false}),
        ]);
        write(
            &root
                .join("w1")
                .join("workbooks")
                .join("a_pp")
                .join("scorecard.json"),
            r#"{"workbook": {"file": "workbook.twbx", "viewUrl": "https://example.test/views/AliasBook/A?x=1", "captureSha256": "cap2"}, "modelPrint": "m2", "rules": {"g1": "g1-a"}, "worksheets": [{"worksheet": "A", "queryPrint": "q2"}]}"#,
        );
        let censuses = BTreeMap::from([("t1".to_owned(), old)]);
        let filled = fill(&mut truth, &root, &censuses).unwrap();
        // `Gone` is in no plan of its tool's census, and `Other` has no run.
        assert_eq!(
            (filled.rows, filled.known, filled.no_run, filled.from_census),
            (6, 4, 1, 3)
        );
        assert_eq!(truth[0]["judged"]["capture"], "cap");
        assert_eq!(truth[5]["judged"]["query"], "q2");
        assert_eq!(truth[5]["judged"]["capture"], "cap2");

        let report = stale(&truth, &main, &[]).unwrap();
        assert_eq!(report.standing.get(&Standing::Current), Some(&2));
        assert_eq!(report.standing.get(&Standing::Stale), Some(&1));
        assert_eq!(report.standing.get(&Standing::Unmatched), Some(&3));
        let x = report
            .rerun
            .iter()
            .find(|w| w.workbook_id == "X Book")
            .unwrap();
        assert_eq!(x.census.as_deref(), Some("X-Book"));
        let kpi = x.sheets.iter().find(|s| s.worksheet == "Kpi").unwrap();
        assert_eq!(kpi.differ, vec![Part::Query]);
        assert!(x.sheets.iter().all(|s| s.worksheet != "Sales by Region"));
        let captures = tmp.path().join("captures");
        write(&captures.join("x.json"), "{}");
        let report = stale(&truth, &main, &[captures]).unwrap();
        let x = report
            .rerun
            .iter()
            .find(|w| w.workbook_id == "X Book")
            .unwrap();
        assert!(
            x.sheets
                .iter()
                .any(|s| s.worksheet == "Sales by Region" && s.differ == vec![Part::Capture])
        );

        // The rules came from the census of the rows' tool, or from the scorecard that recorded
        // them.
        let a = crate::rules::print(&BTreeMap::from([("g1".to_owned(), "g1-a".to_owned())]));
        assert_eq!(truth[0]["judged"]["rules"].as_str(), a.as_deref());
        assert_eq!(truth[5]["judged"]["rules"].as_str(), a.as_deref());
        // Main judges G1 otherwise: every matched row is stale on its rules alone, but for the
        // query that changed too.
        rules_file(&main.join("X-Book"), "g1-b");
        let report = stale(&truth, &main, &[]).unwrap();
        assert_eq!(report.standing.get(&Standing::Current), None);
        assert_eq!(report.standing.get(&Standing::Stale), Some(&3));
        let x = report
            .rerun
            .iter()
            .find(|w| w.workbook_id == "X Book")
            .unwrap();
        let sales = x
            .sheets
            .iter()
            .find(|s| s.worksheet == "Sales by Region")
            .unwrap();
        assert_eq!(sales.differ, vec![Part::Rules]);
        let kpi = x.sheets.iter().find(|s| s.worksheet == "Kpi").unwrap();
        assert_eq!(kpi.differ, vec![Part::Query, Part::Rules]);
        // A census of main that did not record its rules: the rows are unknown, not current.
        std::fs::remove_file(main.join("X-Book").join(crate::rules::RULES_FILE)).unwrap();
        let report = stale(&truth, &main, &[]).unwrap();
        assert_eq!(report.standing.get(&Standing::Current), None);
        assert_eq!(report.standing.get(&Standing::Unknown), Some(&2));
    }
}
