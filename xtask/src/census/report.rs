//! `cargo xtask census report`: what the census found, as `report.json` and `report.md` in the
//! census directory.
//!
//! The shape follows the portfolio summary (`rfm_run::portfolio`): the work plan first (stage
//! outcomes and their causes, then the blockers by construct, ranked by workbooks and by
//! worksheets), then what the workbooks hold. Workbooks are counted, never named, in the
//! tables meant to be copied into the repository's records; `report.json` keeps example ids so
//! that a cause can be reproduced from the census directory, and each workbook's counts of saved
//! dashboards under its id.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use anyhow::Context as _;
use rfm_calc::visit::{Visitor, walk_expr};
use rfm_ir::Severity;
use rfm_ir::calc::Expr;
use rfm_ir::workbook::action::ActionKind;
use rfm_ir::workbook::datasource::{GroupKind, Relation};
use rfm_ir::workbook::worksheet::Filter;
use rfm_ir::workbook::{CalculationClass, ConnectionClass, DataSource, RelationType, Workbook};
use rfm_plan::functions::{Support, support};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::run::{Outcome, STAGES, WorkbookRun};
use super::{EntryStatus, List, census_dir, read_json, write_json};

/// What `census report` is asked to do.
#[derive(Debug, clap::Args)]
pub struct ReportArgs {
    /// The census directory. Default: `.rayfin-migrate/census` in the home directory.
    #[arg(long)]
    dir: Option<PathBuf>,
    /// Rows per table in `report.md`.
    #[arg(long, default_value_t = 30)]
    rows: usize,
}

/// A count of items and of the distinct workbooks they occur in.
#[derive(Debug, Default)]
struct Tally(BTreeMap<String, (usize, BTreeSet<String>)>);

impl Tally {
    fn add(&mut self, key: impl Into<String>, workbook: &str) {
        let entry = self.0.entry(key.into()).or_default();
        entry.0 += 1;
        entry.1.insert(workbook.to_owned());
    }

    /// Adds `count` items of `key` in `workbook`.
    fn add_n(&mut self, key: impl Into<String>, workbook: &str, count: usize) {
        let entry = self.0.entry(key.into()).or_default();
        entry.0 += count;
        entry.1.insert(workbook.to_owned());
    }

    /// Rows ranked by workbooks, then by count.
    fn rows(&self) -> Vec<Row> {
        let mut rows: Vec<Row> = self
            .0
            .iter()
            .map(|(key, (count, workbooks))| Row {
                key: key.clone(),
                count: *count,
                workbooks: workbooks.len(),
                examples: workbooks.iter().take(3).cloned().collect(),
            })
            .collect();
        rows.sort_by(|a, b| {
            b.workbooks
                .cmp(&a.workbooks)
                .then(b.count.cmp(&a.count))
                .then(a.key.cmp(&b.key))
        });
        rows
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct Row {
    key: String,
    count: usize,
    workbooks: usize,
    /// Up to three workbook ids (census directory names), to reproduce from.
    examples: Vec<String>,
}

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct StageSummary {
    stage: String,
    ok: usize,
    incomplete: usize,
    error: usize,
    crash: usize,
    timeout: usize,
    /// The slowest run, in seconds.
    max_seconds: f64,
    median_seconds: f64,
}

/// One blocking construct.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ConstructRow {
    construct: String,
    /// The area of the tool that owns it, as this report assigns it (indicative).
    lane: &'static str,
    /// Where support would be implemented, from the blocker registry.
    support: String,
    worksheets: usize,
    workbooks: usize,
    /// Worksheets it alone blocks.
    sole: usize,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct FunctionRow {
    function: String,
    /// `lowered`, `tableCalculation`, `residual`, `unmapped`, `arity` or `unknown`.
    support: &'static str,
    calls: usize,
    formulas: usize,
    workbooks: usize,
}

/// The whole report.
#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct Report {
    /// A description of the census input.
    list_method: String,
    sample: BTreeMap<String, usize>,
    first_published: BTreeMap<String, usize>,
    stages: Vec<StageSummary>,
    causes: Vec<Row>,
    /// The saved dashboards as they open, of each workbook too.
    dashboards_at_opening: super::opening::AtOpening,
    worksheets: BTreeMap<String, usize>,
    constructs: Vec<ConstructRow>,
    families: Vec<Row>,
    functions: Vec<FunctionRow>,
    formulas: BTreeMap<String, usize>,
    parse_errors: Vec<Row>,
    lod: Vec<Row>,
    table_calcs: Vec<Row>,
    datasources: Vec<Row>,
    connections: Vec<Row>,
    stageable: BTreeMap<String, usize>,
    parameters: Vec<Row>,
    groups: Vec<Row>,
    actions: Vec<Row>,
    filters: Vec<Row>,
    calendars: Vec<Row>,
    versions: Vec<Row>,
    marks: Vec<Row>,
    visual_support: Vec<Row>,
    visual_diagnostics: Vec<Row>,
    placeholders: Vec<Row>,
    /// On-select filter actions whose selection the plan leaves unserved on some planned
    /// targets, by reason (`unservedAction:<reason>`).
    unserved_actions: Vec<Row>,
    /// Their planned targets, counted once per action, by reason.
    unserved_targets: Vec<Row>,
    regex: Vec<Row>,
    /// The map worksheets, read from the workbooks' XML (`rfm_geo::census`).
    maps: rfm_geo::census::Census,
    /// Wholly migrated workbooks ([`rfm_ir::reach`]), the run's definition.
    migrated: MigratedSummary,
    /// What keeps the workbooks from wholly migrated, at the finest grain (`census closure`).
    #[serde(skip_serializing_if = "Option::is_none")]
    closure: Option<super::closure::ClosureSummary>,
    /// Why the closure was not computed: it did not reproduce this report.
    #[serde(skip_serializing_if = "Option::is_none")]
    closure_failure: Option<String>,
}

/// Wholly migrated workbooks, as the run's portfolio counts them ([`rfm_ir::reach::migrated`]).
#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct MigratedSummary {
    /// Workbooks with a data plan, counted here.
    workbooks: usize,
    /// Wholly migrated: a complete app that shows every app worksheet (on a dashboard, in a
    /// tooltip, as a tab), each planned.
    wholly: usize,
    /// A complete app, and every worksheet of the data plan planned.
    plan_wholly: usize,
    /// Workbooks held back, by cause.
    causes: Vec<Row>,
    /// Workbooks held back by that cause alone.
    sole_causes: Vec<Row>,
}

#[derive(Debug, Deserialize)]
struct Extracted {
    workbook: Workbook,
}

/// Runs the command.
pub fn report(args: &ReportArgs) -> anyhow::Result<()> {
    let dir = census_dir(args.dir.as_deref())?;
    // Formulas from unseen workbooks can be deep: parse them on a thread with room to recurse.
    let report = std::thread::Builder::new()
        .stack_size(256 * 1024 * 1024)
        .spawn(move || build(&dir).map(|r| (dir, r)))
        .context("cannot start the report thread")?
        .join()
        .map_err(|_| anyhow::anyhow!("the report panicked"))?;
    let (dir, report) = report?;
    let mut report = report;
    // The closure checks itself against the report as written; it does not fail the report.
    let value = serde_json::to_value(&report)?;
    let closure_dir = dir.clone();
    match std::thread::Builder::new()
        .stack_size(256 * 1024 * 1024)
        .spawn(move || {
            super::closure::analyse(&closure_dir, &value, None, super::closure::STEPS, &[])
        })
        .context("cannot start the closure thread")?
        .join()
        .map_err(|_| anyhow::anyhow!("the closure panicked"))?
    {
        Ok(closure) => report.closure = Some(closure.summary()),
        Err(e) => report.closure_failure = Some(format!("{e:#}")),
    }
    write_json(&dir.join("report.json"), &report)?;
    let markdown = markdown(&report, args.rows);
    super::write_atomically(&dir.join("report.md"), markdown.as_bytes())?;
    print!("{markdown}");
    Ok(())
}

#[derive(Default)]
struct Builder {
    stage_runs: BTreeMap<String, Vec<(Outcome, f64)>>,
    causes: Tally,
    worksheets: BTreeMap<String, usize>,
    construct_sheets: Tally,
    construct_sole: BTreeMap<String, usize>,
    families: Tally,
    calls: BTreeMap<String, (usize, BTreeSet<String>, BTreeSet<String>, Support)>,
    formulas: BTreeMap<String, usize>,
    parse_errors: Tally,
    lod: Tally,
    table_calcs: Tally,
    datasources: Tally,
    connections: Tally,
    stageable: BTreeMap<String, usize>,
    parameters: Tally,
    groups: Tally,
    actions: Tally,
    filters: Tally,
    calendars: Tally,
    versions: Tally,
    marks: Tally,
    visual_support: Tally,
    visual_diagnostics: Tally,
    placeholders: Tally,
    unserved_actions: Tally,
    unserved_targets: Tally,
    regex: Tally,
    maps: rfm_geo::census::Census,
    migrated: MigratedSummary,
    migrated_causes: Tally,
    migrated_sole: Tally,
}

fn build(dir: &Path) -> anyhow::Result<Report> {
    let list_path = dir.join("list.json");
    let list: List = read_json(&list_path)?;
    list.require_workbooks(&list_path)?;
    let from_folder = list.folder.is_some();
    let mut b = Builder::default();
    let mut sample: BTreeMap<String, usize> = BTreeMap::new();
    let mut years: BTreeMap<String, usize> = BTreeMap::new();
    let mut authors = BTreeSet::new();
    let mut ran = Vec::new();
    for entry in &list.entries {
        *sample.entry("listed".into()).or_default() += 1;
        let status = match entry.status {
            EntryStatus::Fetched if from_folder => "found",
            EntryStatus::Fetched => "available",
            EntryStatus::Selected => "notSupplied",
            EntryStatus::NotFound => "notFound",
            EntryStatus::Invalid => "invalidFile",
        };
        *sample.entry(status.into()).or_default() += 1;
        if entry.status != EntryStatus::Fetched {
            continue;
        }
        if !entry.author.is_empty() {
            authors.insert(entry.author.to_ascii_lowercase());
        }
        if !entry.first_published.is_empty() {
            *years
                .entry(entry.first_published.get(..4).unwrap_or("?").to_owned())
                .or_default() += 1;
        }
        let source = if from_folder {
            "fromFolder"
        } else {
            "fromSuppliedList"
        };
        *sample.entry(source.into()).or_default() += 1;
        if let Some(file) = &entry.file {
            b.maps_of(&list.workbook(dir, file));
        }
        let runs = dir.join("runs").join(&entry.id);
        let Ok(outcome) = read_json::<WorkbookRun>(&runs.join("outcome.json")) else {
            *sample.entry("notRun".into()).or_default() += 1;
            continue;
        };
        *sample.entry("run".into()).or_default() += 1;
        b.workbook(&entry.id, &outcome, &runs);
        ran.push(entry.id.clone());
    }
    if !authors.is_empty() {
        sample.insert("authors".into(), authors.len());
    }
    let mut report = b.finish(sample, years);
    report.dashboards_at_opening = super::opening::count(dir, &ran);
    report.list_method = if !from_folder {
        "a list supplied to the census".to_owned()
    } else if list.method.is_empty() {
        "not recorded".to_owned()
    } else {
        list.method
    };
    Ok(report)
}

impl Builder {
    /// Adds the map worksheets of a workbook file; one that cannot be read is counted as such.
    fn maps_of(&mut self, file: &Path) {
        match rfm_tableau::open(file) {
            Ok(workbook) => match rfm_geo::census::profile(&workbook.xml) {
                Ok(sheets) => self.maps.add(&sheets),
                Err(_) => self.maps.unreadable("XML does not parse"),
            },
            Err(_) => self.maps.unreadable("the file cannot be opened"),
        }
    }

    fn workbook(&mut self, id: &str, outcome: &WorkbookRun, runs: &Path) {
        for stage in &outcome.stages {
            self.stage_runs
                .entry(stage.stage.clone())
                .or_default()
                .push((stage.outcome, stage.seconds));
            if let Some(cause) = &stage.cause {
                let outcome = serde_json::to_value(stage.outcome)
                    .ok()
                    .and_then(|v| v.as_str().map(str::to_owned))
                    .unwrap_or_default();
                self.causes
                    .add(format!("{} {outcome}: {cause}", stage.stage), id);
            } else if stage.outcome == Outcome::Timeout {
                self.causes.add(format!("{} timeout", stage.stage), id);
            }
        }
        let extracted = read_json::<Extracted>(&runs.join("extract.json")).ok();
        if let Some(extracted) = &extracted {
            self.extracted(id, &extracted.workbook);
        }
        let plan = read_json::<Value>(&runs.join("plan.json")).ok();
        if let Some(plan) = &plan {
            self.plan(id, plan);
        }
        if let Ok(visual) = read_json::<Value>(&runs.join("visual.json")) {
            self.visual(id, &visual);
        }
        let assembled = read_json::<Value>(&runs.join("assemble.json")).ok();
        let placeholders: Option<BTreeMap<String, usize>> = assembled.as_ref().map(|card| {
            card.get("placeholders")
                .and_then(Value::as_object)
                .into_iter()
                .flatten()
                .map(|(construct, n)| {
                    (
                        construct.clone(),
                        usize::try_from(n.as_u64().unwrap_or(0)).unwrap_or(usize::MAX),
                    )
                })
                .collect()
        });
        for (construct, count) in placeholders.iter().flatten() {
            for _ in 0..*count {
                self.placeholders.add(construct.clone(), id);
            }
        }
        if let (Some(extracted), Some(plan)) = (&extracted, &plan) {
            // The worksheets the app draws on a page of their own (none in a census before them).
            let pages: BTreeSet<String> = assembled
                .as_ref()
                .and_then(|card| card.get("dashboards"))
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter(|page| page.get("tab").and_then(Value::as_bool) == Some(true))
                .filter_map(|page| page.get("dashboard").and_then(Value::as_str))
                .map(str::to_owned)
                .collect();
            self.migrated(id, &extracted.workbook, &pages, plan, placeholders.as_ref());
        }
    }

    /// Whether the workbook is wholly migrated, by the run's definition: the app's worksheets
    /// from the resolved workbook, the plan's blockers, the app's placeholders and omissions.
    fn migrated(
        &mut self,
        id: &str,
        workbook: &Workbook,
        pages: &BTreeSet<String>,
        plan: &Value,
        unfinished: Option<&BTreeMap<String, usize>>,
    ) {
        let model = rfm_resolve::resolve(workbook).model;
        let app = rfm_ir::reach::app_worksheets(workbook, &model);
        let sheets: BTreeMap<String, Vec<String>> = plan
            .pointer("/workbooks/0/worksheets")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|sheet| {
                let name = sheet.get("name").and_then(Value::as_str)?.to_owned();
                if sheet.get("planned").and_then(Value::as_bool) == Some(true) {
                    return Some((name, Vec::new()));
                }
                let mut blockers: Vec<String> = sheet
                    .get("blockers")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(|b| b.get("construct").and_then(Value::as_str))
                    .map(str::to_owned)
                    .collect();
                if blockers.is_empty() {
                    blockers.push(rfm_ir::reach::NOT_PLANNED.to_owned());
                }
                Some((name, blockers))
            })
            .collect();
        let m = rfm_ir::reach::migrated(app, pages, &sheets, unfinished);
        let summary = &mut self.migrated;
        summary.workbooks += 1;
        summary.wholly += usize::from(m.wholly());
        summary.plan_wholly += usize::from(m.plan_wholly());
        for (cause, n) in &m.causes {
            for _ in 0..*n {
                self.migrated_causes.add(cause.clone(), id);
            }
        }
        if let Some((cause, n)) = m.sole_cause() {
            for _ in 0..n {
                self.migrated_sole.add(cause, id);
            }
        }
    }

    fn plan(&mut self, id: &str, plan: &Value) {
        let sheets = plan
            .pointer("/workbooks/0/worksheets")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let mut planned = 0;
        for sheet in &sheets {
            if sheet.get("planned").and_then(Value::as_bool) == Some(true) {
                planned += 1;
                continue;
            }
            let mut constructs: BTreeSet<String> = sheet
                .get("blockers")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|b| b.get("construct").and_then(Value::as_str))
                .map(str::to_owned)
                .collect();
            if constructs.is_empty() {
                constructs.insert("(no blocker named)".to_owned());
            }
            let families: BTreeSet<&str> = constructs
                .iter()
                .map(|c| c.split_once(':').map_or(c.as_str(), |(f, _)| f))
                .collect();
            for family in families {
                self.families.add(family, id);
            }
            if let [only] = constructs.iter().collect::<Vec<_>>().as_slice() {
                *self.construct_sole.entry((*only).clone()).or_default() += 1;
            }
            for construct in constructs {
                self.construct_sheets.add(construct, id);
            }
        }
        if let Some(unserved) = plan
            .pointer("/workbooks/0/unservedActions")
            .and_then(Value::as_object)
        {
            for (reason, count) in unserved {
                let n = |key: &str| {
                    count
                        .get(key)
                        .and_then(Value::as_u64)
                        .and_then(|n| usize::try_from(n).ok())
                        .unwrap_or(0)
                };
                self.unserved_actions
                    .add_n(reason.clone(), id, n("actions"));
                self.unserved_targets
                    .add_n(reason.clone(), id, n("targets"));
            }
        }
        let blocked = sheets.len() - planned;
        *self.worksheets.entry("planned".into()).or_default() += planned;
        *self.worksheets.entry("blocked".into()).or_default() += blocked;
        let key = match (planned, blocked) {
            (0, 0) => "workbooksWithNoWorksheet",
            (_, 0) => "workbooksAllPlanned",
            (0, _) => "workbooksNonePlanned",
            _ => "workbooksSomePlanned",
        };
        *self.worksheets.entry(key.into()).or_default() += 1;
    }

    fn visual(&mut self, id: &str, visual: &Value) {
        // `plans` is one visual plan, a list of them, or an object keyed by data plan.
        let plans: Vec<Value> = match visual.get("plans") {
            Some(plan @ Value::Object(map)) if map.contains_key("worksheets") => vec![plan.clone()],
            Some(Value::Object(map)) => map.values().cloned().collect(),
            Some(Value::Array(list)) => list.clone(),
            _ => Vec::new(),
        };
        for plan in &plans {
            for sheet in plan
                .get("worksheets")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                let support = sheet.get("support").and_then(Value::as_str).unwrap_or("?");
                self.visual_support.add(support, id);
            }
            let mut seen = BTreeSet::new();
            for d in plan
                .get("diagnostics")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                let severity = d.get("severity").and_then(Value::as_str).unwrap_or("");
                if severity == "info" {
                    continue;
                }
                let code = d.get("code").and_then(Value::as_str).unwrap_or("");
                let message = d.get("message").and_then(Value::as_str).unwrap_or("");
                let node = d.get("node").and_then(Value::as_str).unwrap_or("");
                let key = format!("{code} {}", generalize(message));
                if seen.insert((key.clone(), node.to_owned())) {
                    self.visual_diagnostics.add(key, id);
                }
            }
        }
    }

    fn extracted(&mut self, id: &str, wb: &Workbook) {
        self.versions
            .add(wb.version.clone().unwrap_or_else(|| "?".into()), id);
        for p in &wb.parameters {
            let datatype = p.datatype.as_ref().map_or("?", |d| d.as_xml());
            let domain = p.domain_type.as_ref().map_or("?", |d| d.as_xml());
            self.parameters.add(format!("{datatype} {domain}"), id);
        }
        for a in &wb.actions {
            let kind = match &a.kind {
                ActionKind::Filter { .. } => "filter",
                ActionKind::Highlight { .. } => "highlight",
                ActionKind::Url { .. } => "url",
                ActionKind::Navigation { .. } => "navigation",
                ActionKind::Parameter { .. } => "parameter",
                ActionKind::Set { .. } => "set",
                ActionKind::Other { .. } => "other",
            };
            self.actions.add(kind, id);
        }
        let mut kinds = BTreeSet::new();
        for ds in wb.datasources.iter().filter(|d| !d.is_parameters) {
            let kind = self.datasource(id, ds);
            kinds.insert(kind);
        }
        let stageable = match (kinds.is_empty(), kinds.iter().all(|k| *k == "extract")) {
            (true, _) => "noDataSource",
            (false, true) => "everyDataSourceAnExtract",
            (false, false) if kinds.contains("extract") => "someDataSourcesExtracts",
            _ => "noExtract",
        };
        *self.stageable.entry(stageable.into()).or_default() += 1;
        for sheet in &wb.worksheets {
            let used: BTreeSet<&str> = sheet
                .datasources
                .iter()
                .map(|d| d.name.as_str())
                .filter(|n| *n != "Parameters")
                .collect();
            if used.len() > 1 {
                self.datasources.add("blend (a worksheet over several)", id);
            }
            for pane in &sheet.panes {
                self.marks.add(pane.mark.as_xml(), id);
            }
            for f in &sheet.filters {
                self.filter(id, f);
            }
            for dep in &sheet.dependencies {
                for instance in &dep.column_instances {
                    for tc in &instance.table_calcs {
                        let kind = tc.calc_type.as_ref().map_or("?", |t| t.as_xml());
                        let addressing = tc.ordering_type.as_ref().map_or("?", |t| t.as_xml());
                        self.table_calcs
                            .add(format!("quick {kind}, addressing {addressing}"), id);
                    }
                }
                for column in &dep.columns {
                    if let Some(ordering) = column
                        .calculation
                        .as_ref()
                        .and_then(|c| c.table_calc.as_ref())
                    {
                        self.table_calcs
                            .add(format!("calculation, addressing {}", ordering.as_xml()), id);
                    }
                }
            }
        }
    }

    /// Tallies one data source and returns its kind (`extract`, `published` or `live`).
    fn datasource(&mut self, id: &str, ds: &DataSource) -> &'static str {
        let mut classes = BTreeSet::new();
        let mut relations: Vec<&Relation> = Vec::new();
        if let Some(c) = &ds.connection {
            if c.named_connections.is_empty() {
                classes.insert(c.class.as_xml().to_owned());
            }
            for n in &c.named_connections {
                classes.insert(n.connection.class.as_xml().to_owned());
            }
            relations.extend(&c.relations);
        }
        if let Some(graph) = &ds.object_graph {
            for object in &graph.objects {
                for p in &object.properties {
                    relations.extend(&p.relation);
                }
            }
            if !graph.relationships.is_empty() {
                self.datasources.add("relationships", id);
            }
        }
        for class in &classes {
            self.connections.add(class.clone(), id);
        }
        let mut seen = BTreeSet::new();
        let mut tables = BTreeSet::new();
        let mut stack = relations;
        while let Some(r) = stack.pop() {
            match r.kind {
                RelationType::Table => {
                    tables.insert(r.table.clone().unwrap_or_default());
                }
                RelationType::Join => {
                    seen.insert("join");
                }
                RelationType::Union => {
                    seen.insert("union");
                }
                RelationType::Text => {
                    seen.insert("custom SQL");
                }
                _ => {}
            }
            stack.extend(&r.children);
        }
        for s in seen {
            self.datasources.add(s, id);
        }
        if tables.len() > 1 {
            self.datasources.add("several tables", id);
        }
        let published = ds.connection.as_ref().is_some_and(|c| {
            c.class == ConnectionClass::SqlProxy
                || c.named_connections
                    .iter()
                    .any(|n| n.connection.class == ConnectionClass::SqlProxy)
        });
        let kind = if published {
            "published"
        } else if ds
            .extract
            .as_ref()
            .is_some_and(|e| e.enabled != Some(false))
        {
            "extract"
        } else {
            "live"
        };
        self.datasources.add(kind, id);
        self.datasources.add("data sources", id);
        if ds.fiscal_year_start.as_deref().is_some_and(|m| m != "1") {
            self.calendars.add("fiscal year start (data source)", id);
        }
        if let Some(week) = &ds.start_of_week {
            self.calendars.add(format!("week start {week}"), id);
        }
        for group in &ds.groups {
            let kind = match group.kind {
                GroupKind::Set => "set",
                GroupKind::ActionFilter => "action filter group",
                GroupKind::Inclusions => "inclusions",
                GroupKind::Exclusions => "exclusions",
                GroupKind::CombinedField => "combined field",
                GroupKind::Other => "group",
            };
            self.groups.add(kind, id);
        }
        let mut names = BTreeSet::new();
        for column in &ds.columns {
            if column
                .fiscal_year_start
                .as_deref()
                .is_some_and(|m| m != "1")
            {
                self.calendars.add("fiscal year start (field)", id);
            }
            let Some(calc) = &column.calculation else {
                continue;
            };
            match calc.class {
                CalculationClass::Bin => self.groups.add("bin", id),
                CalculationClass::CategoricalBin => self.groups.add("categorical bin", id),
                _ => {}
            }
            if let Some(formula) = &calc.formula
                && names.insert(column.name.clone())
            {
                self.formula(id, formula);
            }
        }
        kind
    }

    fn filter(&mut self, id: &str, f: &Filter) {
        if f.from_action {
            return;
        }
        self.filters.add(format!("class {}", f.class.as_xml()), id);
        if f.context {
            self.filters.add("context", id);
        }
        if let Some(rd) = &f.relative_date {
            let period = rd.period_type.as_deref().unwrap_or("?");
            let anchored = if rd.anchor.is_some() {
                ", anchored"
            } else {
                ""
            };
            self.filters
                .add(format!("relative date {period}{anchored}"), id);
        }
        if let Some(selection) = &f.selection {
            let mut stack = vec![selection];
            let mut functions = BTreeSet::new();
            while let Some(g) = stack.pop() {
                functions.insert(g.function.as_xml().to_owned());
                stack.extend(&g.children);
            }
            if functions.contains("end") {
                self.filters.add("top N (end)", id);
            }
            if functions.contains("filter") {
                self.filters.add("condition (filter)", id);
            }
        }
        if f.shown_as_control {
            self.filters.add("shown as a control", id);
        }
    }

    fn formula(&mut self, id: &str, formula: &str) {
        *self.formulas.entry("formulas".into()).or_default() += 1;
        let parsed = std::panic::catch_unwind(|| rfm_calc::parse(formula));
        let Ok(parsed) = parsed else {
            *self.formulas.entry("parserPanics".into()).or_default() += 1;
            self.parse_errors.add("parser panicked", id);
            return;
        };
        if parsed.has_errors() {
            *self.formulas.entry("withParseErrors".into()).or_default() += 1;
            let codes: BTreeSet<String> = parsed
                .diagnostics
                .iter()
                .filter(|d| d.severity == Severity::Error)
                .map(|d| format!("{} {}", d.code.as_str(), generalize(&d.message)))
                .collect();
            for code in codes {
                self.parse_errors.add(code, id);
            }
        }
        let Some(expr) = &parsed.expr else {
            return;
        };
        let features = rfm_calc::features(expr);
        for kind in &features.lod_kinds {
            self.lod.add(format!("{kind:?}"), id);
        }
        if features.lod_depth > 1 {
            self.lod
                .add(format!("nested, depth {}", features.lod_depth), id);
        }
        let mut calls = Calls(Vec::new(), Vec::new());
        calls.visit_expr(expr);
        for pattern in &calls.1 {
            for key in regex_features(pattern.as_deref()) {
                self.regex.add(key, id);
            }
        }
        let mut in_formula = BTreeSet::new();
        for (name, args) in calls.0 {
            let support = classify(&name, args);
            let entry = self
                .calls
                .entry(name.clone())
                .or_insert_with(|| (0, BTreeSet::new(), BTreeSet::new(), support));
            entry.0 += 1;
            if in_formula.insert(name) {
                entry
                    .1
                    .insert(format!("{id}#{}", self.formulas["formulas"]));
            }
            entry.2.insert(id.to_owned());
            // The weakest support over the call's argument counts.
            if rank(support) > rank(entry.3) {
                entry.3 = support;
            }
        }
    }

    fn finish(self, sample: BTreeMap<String, usize>, years: BTreeMap<String, usize>) -> Report {
        let mut stages = Vec::new();
        for stage in STAGES {
            let runs = self.stage_runs.get(*stage).cloned().unwrap_or_default();
            let mut s = StageSummary {
                stage: (*stage).to_owned(),
                ..StageSummary::default()
            };
            let mut seconds: Vec<f64> = Vec::new();
            for (outcome, secs) in &runs {
                match outcome {
                    Outcome::Ok => s.ok += 1,
                    Outcome::Incomplete => s.incomplete += 1,
                    Outcome::Error => s.error += 1,
                    Outcome::Crash => s.crash += 1,
                    Outcome::Timeout => s.timeout += 1,
                }
                seconds.push(*secs);
            }
            seconds.sort_by(f64::total_cmp);
            s.max_seconds = seconds.last().copied().unwrap_or(0.0);
            s.median_seconds = seconds.get(seconds.len() / 2).copied().unwrap_or(0.0);
            stages.push(s);
        }
        let mut constructs: Vec<ConstructRow> = self
            .construct_sheets
            .0
            .iter()
            .map(|(construct, (sheets, workbooks))| ConstructRow {
                construct: construct.clone(),
                lane: lane(construct),
                support: rfm_plan::blockers::lookup(construct)
                    .map(|c| c.support.to_owned())
                    .unwrap_or_default(),
                worksheets: *sheets,
                workbooks: workbooks.len(),
                sole: self.construct_sole.get(construct).copied().unwrap_or(0),
            })
            .collect();
        constructs.sort_by(|a, b| {
            b.workbooks
                .cmp(&a.workbooks)
                .then(b.worksheets.cmp(&a.worksheets))
                .then(a.construct.cmp(&b.construct))
        });
        let mut functions: Vec<FunctionRow> = self
            .calls
            .iter()
            .map(|(name, (calls, formulas, workbooks, s))| FunctionRow {
                function: name.clone(),
                support: label(*s),
                calls: *calls,
                formulas: formulas.len(),
                workbooks: workbooks.len(),
            })
            .collect();
        functions.sort_by(|a, b| {
            b.workbooks
                .cmp(&a.workbooks)
                .then(b.calls.cmp(&a.calls))
                .then(a.function.cmp(&b.function))
        });
        Report {
            list_method: String::new(),
            sample,
            first_published: years,
            stages,
            causes: self.causes.rows(),
            dashboards_at_opening: super::opening::AtOpening::default(),
            worksheets: self.worksheets,
            constructs,
            families: self.families.rows(),
            functions,
            formulas: self.formulas,
            parse_errors: self.parse_errors.rows(),
            lod: self.lod.rows(),
            table_calcs: self.table_calcs.rows(),
            datasources: self.datasources.rows(),
            connections: self.connections.rows(),
            stageable: self.stageable,
            parameters: self.parameters.rows(),
            groups: self.groups.rows(),
            actions: self.actions.rows(),
            filters: self.filters.rows(),
            calendars: self.calendars.rows(),
            versions: self.versions.rows(),
            marks: self.marks.rows(),
            visual_support: self.visual_support.rows(),
            visual_diagnostics: self.visual_diagnostics.rows(),
            placeholders: self.placeholders.rows(),
            unserved_actions: self.unserved_actions.rows(),
            unserved_targets: self.unserved_targets.rows(),
            regex: self.regex.rows(),
            maps: self.maps,
            migrated: MigratedSummary {
                causes: self.migrated_causes.rows(),
                sole_causes: self.migrated_sole.rows(),
                ..self.migrated
            },
            closure: None,
            closure_failure: None,
        }
    }
}

/// Every call in a formula: the name as written, upper-cased, and the argument count; and the
/// pattern of every regular-expression call (`None` when it is not a literal).
struct Calls(Vec<(String, usize)>, Vec<Option<String>>);

impl Visitor for Calls {
    fn visit_expr(&mut self, expr: &Expr) {
        if let Expr::Call(call) = expr {
            let name = call
                .function
                .as_ref()
                .map_or_else(|| call.name.to_ascii_uppercase(), |f| f.name.clone());
            if name.starts_with("REGEXP_") {
                self.1.push(match call.args.get(1) {
                    Some(Expr::String(s)) => Some(s.value.clone()),
                    _ => None,
                });
            }
            self.0.push((name, call.args.len()));
        }
        walk_expr(self, expr);
    }
}

/// What a regular-expression pattern uses where Java's syntax (Spark's) and ICU's (Tableau's)
/// differ (`docs/spikes/functions.md`, "Regular expressions").
fn regex_features(pattern: Option<&str>) -> Vec<&'static str> {
    let Some(p) = pattern else {
        return vec!["pattern not a literal"];
    };
    let mut keys = vec!["pattern literal"];
    if p.contains("\\s") {
        keys.push("\\s (differs on U+000B, U+0085)");
    }
    if p.contains("--[") {
        keys.push("set difference --[ (ICU only)");
    }
    if p.contains("\\p{") || p.contains("\\P{") {
        keys.push("\\p{…} property");
    }
    if !p.is_ascii() {
        keys.push("text outside ASCII");
    }
    keys
}

/// The planner's support for a call, or the parser's verdict on a name or arity it does not
/// accept.
fn classify(name: &str, args: usize) -> Support {
    use rfm_calc::functions::{Resolution, resolve};
    match resolve(name, args) {
        Resolution::Exact(spec) => support(&spec.resolved(), args),
        Resolution::WrongArity(_) => Support::Arity,
        _ => Support::Unknown,
    }
}

const fn rank(s: Support) -> u8 {
    match s {
        Support::Lowered => 0,
        Support::TableCalculation => 1,
        Support::Arity => 2,
        Support::Unmapped(_) => 3,
        Support::Residual(_) => 4,
        Support::Unknown => 5,
    }
}

const fn label(s: Support) -> &'static str {
    match s {
        Support::Lowered => "lowered",
        Support::TableCalculation => "tableCalculation",
        Support::Arity => "arity",
        Support::Unmapped(_) => "unmapped",
        Support::Residual(_) => "residual",
        Support::Unknown => "unknown",
    }
}

/// The area of the tool that owns a blocking construct (indicative: the registry names a module, not a
/// person).
fn lane(construct: &str) -> &'static str {
    let family = construct.split_once(':').map_or(construct, |(f, _)| f);
    match family {
        "function"
        | "aggregate"
        | "operator"
        | "datePart"
        | "literal"
        | "dax"
        | "spark"
        | "ifBranchTypes"
        | "ifCondition"
        | "aggregateInRowExpression"
        | "rowValueInAggregate"
        | "aggregateDimension"
        | "untypedNull"
        | "calcDepth"
        | "collation"
        | "invalidExpression" => "functions",
        "actionFilter"
        | "conditionFilter"
        | "contextFilter"
        | "datasourceFilter"
        | "filterMember"
        | "measureFilter"
        | "memberFilterStage"
        | "memberRangeFilter"
        | "quotedMember"
        | "rangeFilter"
        | "relativeDateFilter"
        | "selectionFilter"
        | "tableCalcFilter"
        | "topNFilter"
        | "undecidedFilter"
        | "unresolvedFilterField"
        | "filterControl"
        | "filterControlDomain"
        | "staleActionField"
        | "selectionFieldAbsent"
        | "unservedAction"
        | "measureFilterAcrossGrains" => "filters",
        "parameter" | "parameterFilter" | "clock" => "parameters",
        "tableCalcField"
        | "tableCalcOrdering"
        | "tableCalcSort"
        | "tableCalcTextOrder"
        | "stackedTableCalcs"
        | "quickTableCalc"
        | "domainCompletion"
        | "tableCalcAfterMeasureFilter"
        | "measureNames"
        | "measureValues"
        | "totals"
        | "showFullRange"
        | "paneGrains"
        | "layerCopies"
        | "forecast"
        | "incompleteGrain"
        | "booleanAcrossGrains"
        | "nameCollision"
        | "nothingToQuery"
        | "derivation" => "view",
        "lodDimensionExpression"
        | "lodInExpression"
        | "dynamicFixed"
        | "excludeDerivedDimension"
        | "nestedLod"
        | "multipleTables"
        | "multipleDatasources"
        | "unstagedColumn"
        | "unstagedSource"
        | "columnType"
        | "set"
        | "inSet"
        | "setMembership"
        | "group"
        | "bin"
        | "combinedField"
        | "generated"
        | "measureRole"
        | "measureDerivation"
        | "disaggregatedMeasure"
        | "noDatasource"
        | "lostField"
        | "unresolvedField"
        | "unresolvedInstance"
        | "unresolvedReference"
        | "unresolvedCalc"
        | "actionFilterField" => "model",
        _ => "unassigned",
    }
}

/// Replaces bracketed names, quoted text and numbers, so that one message on many workbooks
/// counts once per kind.
fn generalize(message: &str) -> String {
    let mut out = String::new();
    let mut depth = 0usize;
    for c in message.chars() {
        match c {
            '[' => {
                if depth == 0 {
                    out.push_str("[…]");
                }
                depth += 1;
            }
            ']' if depth > 0 => depth -= 1,
            _ if depth > 0 => {}
            other => out.push(other),
        }
    }
    super::run::normalize(&out)
}

fn markdown(r: &Report, rows: usize) -> String {
    let mut s = String::new();
    let _ = writeln!(s, "# Census report\n");
    let _ = writeln!(s, "## Sample\n");
    let _ = writeln!(s, "- list: {}", r.list_method);
    for (k, v) in &r.sample {
        let _ = writeln!(s, "- {k}: {v}");
    }
    let years: Vec<String> = r
        .first_published
        .iter()
        .map(|(y, n)| format!("{y}: {n}"))
        .collect();
    if !years.is_empty() {
        let _ = writeln!(s, "- first published: {}", years.join(", "));
    }
    let _ = writeln!(s);
    let _ = writeln!(s, "## Stages\n");
    let _ = writeln!(
        s,
        "| Stage | ok | incomplete | error | crash | timeout | median s | max s |\n|---|---|---|---|---|---|---|---|"
    );
    for st in &r.stages {
        let _ = writeln!(
            s,
            "| {} | {} | {} | {} | {} | {} | {} | {} |",
            st.stage,
            st.ok,
            st.incomplete,
            st.error,
            st.crash,
            st.timeout,
            st.median_seconds,
            st.max_seconds
        );
    }
    table(&mut s, "Causes (stage, outcome, cause)", &r.causes, rows);
    s.push_str(&r.dashboards_at_opening.markdown());
    if let Some(old) = (r.constructs.iter()).find(|c| c.construct == "unstagedSource:tde") {
        let _ = writeln!(
            s,
            "\nBlocked by an extract in the old `.tde` format: {} worksheets in {} workbooks. In \
             Tableau Desktop 10.5 or later, refresh or upgrade the extract and save the packaged \
             workbook; then run the census again.",
            old.worksheets, old.workbooks
        );
    }
    let _ = writeln!(s, "\n## Worksheets\n");
    for (k, v) in &r.worksheets {
        let _ = writeln!(s, "- {k}: {v}");
    }
    let m = &r.migrated;
    let _ = writeln!(
        s,
        "\n## Wholly migrated\n\n- wholly migrated as planned (tooltips not evaluated): {} of {} \
         workbooks\n- every worksheet of the plan also plans (and a complete app): {} of {}",
        m.wholly, m.workbooks, m.plan_wholly, m.workbooks
    );
    let _ = writeln!(
        s,
        "\nThe app's worksheets: those on its dashboards, those a tooltip shows and those the \
         published workbook shows as a tab; a hidden or unused worksheet is not counted. A \
         worksheet in a tooltip (`vizInTooltip`) holds the workbook back: the app's tooltips \
         draw none. A worksheet reached only as a tab is drawn on a page of its own; an app \
         without that page (a census before such pages) holds it back (`standaloneSheet`). A \
         census cannot hover: a run also requires every dashboard worksheet's tooltips compared \
         and agreeing (`tooltips:<cause>` when not), so a run's number is at most this one."
    );
    table(&mut s, "Held back, by cause", &m.causes, rows);
    table(&mut s, "Held back by one cause alone", &m.sole_causes, rows);
    let _ = writeln!(s, "\n## Closure (finest causes)\n");
    match (&r.closure, &r.closure_failure) {
        (Some(c), _) => s.push_str(&c.markdown),
        (None, Some(why)) => {
            let _ = writeln!(s, "Not computed: {}", why.replace('\n', "; "));
        }
        (None, None) => {}
    }
    let _ = writeln!(
        s,
        "\n## Blocking constructs\n\n| Construct | Lane | Workbooks | Worksheets | Sole blocker |\n|---|---|---|---|---|"
    );
    for c in r.constructs.iter().take(rows * 2) {
        let _ = writeln!(
            s,
            "| `{}` | {} | {} | {} | {} |",
            c.construct, c.lane, c.workbooks, c.worksheets, c.sole
        );
    }
    let mut by_sheets: Vec<&ConstructRow> = r.constructs.iter().collect();
    by_sheets.sort_by(|a, b| {
        b.worksheets
            .cmp(&a.worksheets)
            .then(a.construct.cmp(&b.construct))
    });
    let _ = writeln!(
        s,
        "\n### By worksheets\n\n| Construct | Lane | Worksheets | Workbooks |\n|---|---|---|---|"
    );
    for c in by_sheets.iter().take(rows) {
        let _ = writeln!(
            s,
            "| `{}` | {} | {} | {} |",
            c.construct, c.lane, c.worksheets, c.workbooks
        );
    }
    table(&mut s, "Families (worksheets blocked)", &r.families, rows);
    table(
        &mut s,
        "Filter actions unserved on planned targets (actions, by reason)",
        &r.unserved_actions,
        rows,
    );
    table(
        &mut s,
        "Planned targets of unserved filter actions (by reason)",
        &r.unserved_targets,
        rows,
    );
    let _ = writeln!(s, "\n## Functions\n");
    for (k, v) in &r.formulas {
        let _ = writeln!(s, "- {k}: {v}");
    }
    let _ = writeln!(
        s,
        "\n| Function | Support | Workbooks | Formulas | Calls |\n|---|---|---|---|---|"
    );
    for f in r.functions.iter().take(rows * 3) {
        let _ = writeln!(
            s,
            "| `{}` | {} | {} | {} | {} |",
            f.function, f.support, f.workbooks, f.formulas, f.calls
        );
    }
    let not_lowered: Vec<&FunctionRow> = r
        .functions
        .iter()
        .filter(|f| f.support != "lowered")
        .collect();
    let _ = writeln!(
        s,
        "\n### Not lowered by a rule\n\n| Function | Support | Workbooks | Calls |\n|---|---|---|---|"
    );
    for f in not_lowered.iter().take(rows * 2) {
        let _ = writeln!(
            s,
            "| `{}` | {} | {} | {} |",
            f.function, f.support, f.workbooks, f.calls
        );
    }
    table(&mut s, "Parse errors", &r.parse_errors, rows);
    table(&mut s, "Level of detail", &r.lod, rows);
    table(&mut s, "Table calculations", &r.table_calcs, rows);
    table(&mut s, "Data sources", &r.datasources, rows);
    table(&mut s, "Connection classes", &r.connections, rows);
    let _ = writeln!(s, "\n### Stageable (workbooks)\n");
    for (k, v) in &r.stageable {
        let _ = writeln!(s, "- {k}: {v}");
    }
    table(&mut s, "Parameters (type, domain)", &r.parameters, rows);
    table(&mut s, "Sets, groups and bins", &r.groups, rows);
    table(&mut s, "Actions", &r.actions, rows);
    table(&mut s, "Filters", &r.filters, rows);
    table(&mut s, "Calendars", &r.calendars, rows);
    table(&mut s, "File-format versions", &r.versions, rows);
    table(&mut s, "Mark types (panes)", &r.marks, rows);
    table(
        &mut s,
        "Visual plan support (worksheets)",
        &r.visual_support,
        rows,
    );
    table(
        &mut s,
        "Visual diagnostics (warnings and above)",
        &r.visual_diagnostics,
        rows,
    );
    table(&mut s, "App placeholders", &r.placeholders, rows);
    table(&mut s, "Regular-expression patterns", &r.regex, rows);
    let _ = writeln!(s);
    s.push_str(&r.maps.markdown());
    s
}

fn table(s: &mut String, title: &str, rows: &[Row], limit: usize) {
    let _ = writeln!(
        s,
        "\n## {title}\n\n| Key | Workbooks | Count |\n|---|---|---|"
    );
    for r in rows.iter().take(limit) {
        let _ = writeln!(
            s,
            "| {} | {} | {} |",
            r.key.replace('|', "\\|"),
            r.workbooks,
            r.count
        );
    }
    if rows.len() > limit {
        let _ = writeln!(s, "| … {} more | | |", rows.len() - limit);
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, SystemTime};

    use serde_json::{Value, json};

    use super::{
        ConstructRow, List, Report, build, generalize, lane, markdown, read_json, write_json,
    };

    #[test]
    fn a_supplied_list_is_read_and_reported_without_its_origin() {
        let dir = tempfile::tempdir().unwrap();
        let workbooks = dir.path().join("workbooks");
        std::fs::create_dir(&workbooks).unwrap();
        let workbook = workbooks.join("orders.twb");
        std::fs::write(&workbook, "<workbook/>").unwrap();
        let list_path = dir.path().join("list.json");
        write_json(
            &list_path,
            &serde_json::json!({
                "method": "legacy listing metadata",
                "entries": [
                    { "id": "orders", "repo": "Orders", "author": "author", "source": "search:orders",
                      "firstPublished": "2021-01-01", "lastPublished": "2022-01-01", "size": 11,
                      "status": "fetched", "file": "orders.twb" },
                    { "id": "pending", "status": "selected" },
                    { "id": "missing", "status": "notFound" },
                    { "id": "invalid", "status": "invalid" }
                ]
            }),
        )
        .unwrap();
        let list: List = read_json(&list_path).unwrap();
        let entry = &list.entries[0];
        assert_eq!(entry.repo, "Orders");
        assert_eq!(
            list.workbook(dir.path(), entry.file.as_deref().unwrap()),
            workbook
        );

        let report = build(dir.path()).unwrap();
        let text = markdown(&report, 1);
        let (_, rest) = text.split_once("## Sample\n\n").unwrap();
        let (sample, _) = rest.split_once("## Stages").unwrap();
        assert_eq!(
            sample,
            "- list: a list supplied to the census\n\
             - authors: 1\n- available: 1\n- fromSuppliedList: 1\n- invalidFile: 1\n\
             - listed: 4\n- notFound: 1\n- notRun: 1\n- notSupplied: 1\n- first published: 2021: 1\n\n"
        );
        // A workbook that did not run is in the Sample lines, not among those without an app.
        assert!(text.contains(" or two with one app name): 0\n"));
    }

    #[test]
    fn a_list_built_from_a_folder_keeps_its_description() {
        let folder = tempfile::tempdir().unwrap();
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(folder.path().join("orders.twb"), "<workbook/>").unwrap();
        let list = super::super::local::list(folder.path()).unwrap();
        write_json(&dir.path().join("list.json"), &list).unwrap();

        let report = build(dir.path()).unwrap();
        let text = markdown(&report, 1);
        let (_, rest) = text.split_once("## Sample\n\n").unwrap();
        let (sample, _) = rest.split_once("## Stages").unwrap();
        assert_eq!(
            sample,
            "- list: built by `census run --from` from a local folder of 1 workbook files \
             (.twb and .twbx, subfolders included), read in place, with no network; ids from \
             file names\n- found: 1\n- fromFolder: 1\n- listed: 1\n- notRun: 1\n\n"
        );
    }

    /// The assembler's golden app: "Overview" opens with three worksheets and a placeholder,
    /// "Details" with two and a button that shows one more zone, and every worksheet has a query.
    fn golden() -> Value {
        let text = include_str!("../../../crates/assemble/tests/golden/app-input.json");
        serde_json::from_str(text).unwrap()
    }

    type FleetInputs = Vec<(u64, Value)>;

    /// `dashboardsAtOpening` and `report.md` for workbooks given as an id, an app name (empty: no
    /// app) and the app inputs in `fleet-0`, `fleet-1` and so on, each with its age in seconds.
    fn at_opening(workbooks: &[(&str, &str, FleetInputs)]) -> (Value, String) {
        let dir = tempfile::tempdir().unwrap();
        let mut entries = Vec::new();
        for (id, app, inputs) in workbooks {
            entries.push(json!({ "id": id, "status": "fetched" }));
            let run = dir.path().join("runs").join(id);
            write_json(
                &run.join("outcome.json"),
                &json!({ "id": id, "stages": [] }),
            )
            .unwrap();
            if !app.is_empty() {
                write_json(&run.join("assemble.json"), &json!({ "app": app })).unwrap();
            }
            for (fleet, (age, input)) in inputs.iter().enumerate() {
                let path = format!("fleet-{fleet}/runs/{app}/app-input.json");
                let path = dir.path().join(path);
                write_json(&path, input).unwrap();
                let file = std::fs::File::options().write(true).open(&path).unwrap();
                file.set_modified(SystemTime::now() - Duration::from_secs(*age))
                    .unwrap();
            }
        }
        let list = json!({ "entries": entries });
        write_json(&dir.path().join("list.json"), &list).unwrap();
        let report = build(dir.path()).unwrap();
        let mut json = serde_json::to_value(&report).unwrap();
        (json["dashboardsAtOpening"].take(), markdown(&report, 1))
    }

    fn counts(row: &Value) -> [Option<u64>; 7] {
        [
            "saved",
            "withWorksheets",
            "queryBehindEvery",
            "queryNotBehindEvery",
            "fourOrMore",
            "fourOrMoreQueryBehindEvery",
            "nothingUnfinished",
        ]
        .map(|key| row[key].as_u64())
    }

    #[test]
    fn a_saved_dashboard_counts_when_every_worksheet_it_opens_with_has_a_query() {
        type Case = (&'static str, fn(&mut Value), [u64; 7]);
        fn unfinished() -> Value {
            json!([{ "construct": "mark", "detail": "a polygon" }])
        }
        /// "Overview" opens with a fourth worksheet where its placeholder was.
        fn fourth(app: &mut Value) {
            let page = &mut app["dashboards"][0];
            page["plan"]["zones"][12]["content"] =
                json!({ "type": "worksheet", "worksheet": "ws:Sales Mix" });
            page["zones"][6]["content"] = page["zones"][2]["content"].clone();
            page["zones"][6]["content"]["sheet"] = json!("ws:Sales Mix");
        }
        let cases: [Case; 13] = [
            ("as-saved", |_| {}, [2, 2, 2, 0, 0, 0, 1]),
            (
                "no-query",
                |app| app["queries"][3]["dax"] = Value::Null,
                [2, 2, 1, 1, 0, 0, 0],
            ),
            (
                "query-but-placeholder",
                |app| app["sheets"][3]["blockers"] = unfinished(),
                [2, 2, 1, 1, 0, 0, 0],
            ),
            (
                "left-out-of-the-app",
                |app| app["dashboards"][1]["zones"][3]["content"] = json!({ "kind": "frame" }),
                [2, 2, 1, 1, 0, 0, 0],
            ),
            (
                "drawn-after-a-click",
                |app| {
                    app["dashboards"][1]["zones"][3]["shownBy"] = json!("notesShown");
                    // Another button, open at first, shows nothing of this one.
                    let toggles = app["dashboards"][1]["toggles"].as_array_mut().unwrap();
                    toggles.push(toggles[0].clone());
                    toggles[1]["name"] = json!("otherShown");
                    toggles[1]["initiallyShown"] = json!(true);
                },
                [2, 2, 1, 1, 0, 0, 0],
            ),
            (
                "button-open-at-first",
                |app| {
                    app["dashboards"][1]["zones"][3]["shownBy"] = json!("notesShown");
                    app["dashboards"][1]["toggles"][0]["initiallyShown"] = json!(true);
                },
                [2, 2, 2, 0, 0, 0, 1],
            ),
            (
                // A worksheet without a query and with an omission, and a placeholder.
                "behind-a-closed-button",
                |app| {
                    app["queries"][5]["dax"] = Value::Null;
                    app["sheets"][5]["omissions"] = unfinished();
                    app["dashboards"][1]["plan"]["zones"][7]["content"] =
                        json!({ "type": "worksheet", "worksheet": "ws:Sales Mix" });
                    app["dashboards"][1]["zones"][5]["content"] =
                        app["dashboards"][0]["zones"][6]["content"].clone();
                },
                [2, 2, 2, 0, 0, 0, 1],
            ),
            (
                "page-omission",
                |app| app["dashboards"][1]["omissions"] = unfinished(),
                [2, 2, 2, 0, 0, 0, 0],
            ),
            (
                "worksheet-omission",
                |app| app["sheets"][3]["omissions"] = unfinished(),
                [2, 2, 2, 0, 0, 0, 0],
            ),
            (
                "one-worksheet-twice",
                |app| {
                    let zones = &mut app["dashboards"][0]["plan"]["zones"];
                    zones[12]["content"] = zones[7]["content"].clone();
                },
                [2, 2, 2, 0, 0, 0, 1],
            ),
            ("four", fourth, [2, 2, 2, 0, 1, 1, 2]),
            (
                "four-one-without-a-query",
                |app| {
                    fourth(app);
                    app["queries"][5]["dax"] = Value::Null;
                },
                [2, 2, 1, 1, 1, 0, 1],
            ),
            (
                "opens-with-no-worksheet",
                |app| {
                    let zones = &mut app["dashboards"][1]["plan"]["zones"];
                    zones[4]["visibility"]["initiallyVisible"] = json!(false);
                    zones[5]["visibility"]["initiallyVisible"] = json!(false);
                },
                [2, 1, 1, 0, 0, 0, 0],
            ),
        ];
        let workbooks = cases.each_ref().map(|(id, change, _)| {
            let mut app = golden();
            change(&mut app);
            (*id, *id, vec![(0, app)])
        });
        let (found, text) = at_opening(&workbooks);
        let mut total = [0; 7];
        for (n, (id, _, want)) in cases.iter().enumerate() {
            let row = &found["workbooks"][n];
            assert_eq!(
                (row["id"].as_str(), counts(row)),
                (Some(*id), want.map(Some))
            );
            total = std::array::from_fn(|k| total[k] + want[k]);
        }
        assert_eq!(counts(&found["total"]), total.map(Some));
        assert!(found["total"].get("id").is_none());
        let (_, rest) = text
            .split_once("\n## Saved dashboards at opening\n\n")
            .unwrap();
        let (section, _) = rest.split_once("\n## Worksheets\n").unwrap();
        assert_eq!(
            section,
            "- with a query behind every worksheet: 20 of 25\n\
             - the same, with four or more worksheets: 1 of 2\n\
             - with a query behind every worksheet, and nothing marked unfinished: 7 of 25\n\
             - workbooks not counted (no app to read, or two with one app name): 0\n\n\
             Counted are the dashboards that show a worksheet when they open, and the worksheets \
             they show then. A query behind a worksheet means that the tool wrote one for a chart \
             of the app: the app was not built, no query ran, and no number was compared with \
             Tableau. Each workbook's counts are in `report.json`, under `dashboardsAtOpening`.\n"
        );
    }

    #[test]
    fn a_workbook_without_one_readable_app_input_is_not_counted() {
        let mut stale = golden();
        stale["queries"][3]["dax"] = Value::Null;
        let mut no_plan = golden();
        no_plan["dashboards"][1]["plan"] = Value::Null;
        let (found, text) = at_opening(&[
            ("one-name", "same", vec![(0, golden())]),
            ("one-name-too", "same", vec![]),
            ("no-app", "", vec![]),
            ("lost", "lost", vec![]),
            (
                "older-form",
                "older-form",
                vec![(0, json!({ "version": 1 }))],
            ),
            ("no-plan", "no-plan", vec![(0, no_plan)]),
            // Run again, and assembled in another fleet.
            ("again", "again", vec![(60, stale.clone()), (0, golden())]),
            ("back", "back", vec![(0, golden()), (60, stale)]),
        ]);
        assert_eq!(
            found["notCounted"],
            json!([
                "one-name",
                "one-name-too",
                "no-app",
                "lost",
                "older-form",
                "no-plan"
            ])
        );
        assert_eq!(found["workbooks"][0]["id"], "again");
        assert_eq!(found["workbooks"][1]["id"], "back");
        assert_eq!(counts(&found["total"]), [4, 4, 4, 0, 0, 0, 2].map(Some));
        assert!(
            text.contains(
                "- workbooks not counted (no app to read, or two with one app name): 6\n"
            )
        );
    }

    #[test]
    fn an_old_extract_is_named_with_what_to_do() {
        let text = |construct: &str| {
            let report = Report {
                constructs: vec![ConstructRow {
                    construct: construct.to_owned(),
                    lane: "model",
                    support: String::new(),
                    worksheets: 5,
                    workbooks: 2,
                    sole: 4,
                }],
                ..Report::default()
            };
            markdown(&report, 1)
        };
        let line = "\nBlocked by an extract in the old `.tde` format: 5 worksheets in 2 workbooks. \
                    In Tableau Desktop 10.5 or later, refresh or upgrade the extract and save the \
                    packaged workbook; then run the census again.\n\n## Worksheets\n";
        assert!(text("unstagedSource:tde").contains(line));
        assert!(!text("unstagedSource:other").contains("`.tde`"));
    }

    #[test]
    fn messages_are_generalized_and_constructs_have_a_lane() {
        assert_eq!(
            generalize("field [ds].[a [b]] in \"Sheet 1\" has 3 values"),
            "field […].[…] in \"…\" has N values"
        );
        assert_eq!(lane("function:LEFT"), "functions");
        assert_eq!(lane("topNFilter"), "filters");
        assert_eq!(lane("somethingNew"), "unassigned");
    }
}
