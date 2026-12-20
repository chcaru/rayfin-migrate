//! `cargo xtask census changed`: which worksheets a change alters between two censuses, and
//! whether each one that needs judging can be judged against a capture of Tableau's view.
//!
//! A worksheet's query text is what a census writes for it under `runs/<id>/plan/<plan>/queries/`:
//! its own query (`<worksheet>.dax`, named by `rfm_pipeline::run::unique_slug` in plan order),
//! the fused queries it is a member of (`fused/<name>.dax`) and the saved requests it issues,
//! directly or through one of those fused queries (`requests/<name>.dax`). Fused and request
//! texts are compared as sets, not by file name, since their numbering can shift when another
//! worksheet's planning changes. Blockers are compared by code, construct and node, never by
//! message.
//!
//! It reports and never judges: it exits 0 whatever it finds. Its output names workbooks and
//! worksheets; it is evidence for a pull request, never a file to commit.
//!
//! A capture is matched to a census workbook by what it records, the view URL it was taken
//! from (`/views/<repo>/`), against the workbook's Tableau Public name in the census list, never
//! by its file name: a fleet files its captures under its own, shorter ids.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, bail};
use rfm_ir::oracle::OracleCapture;
use serde::Serialize;
use serde_json::Value;

pub use kind::Change;

mod kind;

/// What `census changed` is asked to do.
#[derive(Debug, clap::Args)]
pub struct ChangedArgs {
    /// The census before the change: its directory, or its `runs` directory.
    #[arg(long)]
    base: PathBuf,
    /// The census after the change.
    #[arg(long)]
    new: PathBuf,
    /// A directory searched, with its subdirectories, for captures of Tableau's view. A capture
    /// belongs to the census workbook whose Tableau Public name (`repo` in the census's
    /// `list.json`) its view URL names (`.../views/<repo>/...`), whatever the file is called.
    /// Repeatable. A file named as one the tool or a build writes and that is never a capture
    /// (`*.evidence.json`, `*.stamp.json`, scenario files, `plan.json`, `package.json`, ...;
    /// see `never_a_capture`) is not opened, nor is a `node_modules` directory or a run
    /// directory (one holding `scorecard.json`): a run reads its capture where it is and never
    /// writes one into its own directory.
    #[arg(long = "captures")]
    captures: Vec<PathBuf>,
    /// A capture index: `{"captures": [{"capture": <path>, "viewUrl": <url>, ...}]}`, other
    /// fields ignored. Its captures are taken with the view URL it records instead of opening
    /// each file to find it; a relative path is resolved against the index's directory or the
    /// nearest of its ancestors where the file exists. Alone, it is the only source of
    /// captures; with `--captures`, the directories are still searched for files it does not
    /// list. A capture's view URL is checked against the index's when the capture of a
    /// worksheet to judge is read.
    #[arg(long = "capture-index")]
    capture_index: Option<PathBuf>,
    /// Only for a census workbook whose list records no `repo` (a census built from a folder):
    /// a JSON array of rows `{"workbook": <the id a capture's file is named after>,
    /// "workbookId": <census id>}`, such as a fleet truth file. Without it, or when it names no
    /// such workbook, the capture's file name is taken as the census id.
    #[arg(long = "id-map")]
    id_map: Option<PathBuf>,
    /// Also write the whole comparison, every worksheet with its status, as JSON here.
    #[arg(long)]
    json: Option<PathBuf>,
    /// Also compare each workbook's model by its content ids (`rfm_pipeline::content`): the
    /// table set id, over what the derive notebook is given, and the model id, which adds the
    /// model's definition. Computed from each census's plan with no Fabric, for one staged copy
    /// (the same staging id and run on both sides, no bound table), so a change is the plan's.
    #[arg(long)]
    models: bool,
    /// Only the census workbooks named in this file, one census id per line (`#` starts a
    /// comment); an id that neither census holds is reported.
    #[arg(long)]
    workbooks: Option<PathBuf>,
}

/// Which workbooks a comparison covers, and whether it compares their models.
#[derive(Debug, Clone, Default)]
pub struct Scope {
    /// Only these census ids; all when `None`.
    pub workbooks: Option<BTreeSet<String>>,
    /// Compare each workbook's model by its content ids.
    pub models: bool,
}

/// How a workbook's model differs between the two censuses, by its content ids.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ModelStatus {
    /// The same table set id and model id: the model carries over.
    Unchanged,
    /// The same table set id, another model id: a new model over the same tables, with no
    /// derive and no wait for new tables to become readable.
    DefinitionOnly,
    /// Another table set id: a derive, a new model and its first refresh.
    TablesChanged,
    /// A side has no model (no planned table, no plan, or a plan that cannot be read).
    NoModel,
}

impl ModelStatus {
    const fn label(self) -> &'static str {
        match self {
            Self::Unchanged => "unchanged",
            Self::DefinitionOnly => "definition only",
            Self::TablesChanged => "tables changed",
            Self::NoModel => "no model on a side",
        }
    }
}

/// A workbook's content ids as one census plans its model.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelIds {
    pub tables: String,
    pub model: String,
}

/// One workbook's model in the comparison.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelRow {
    pub workbook: String,
    pub status: ModelStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base: Option<ModelIds>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub new: Option<ModelIds>,
    /// For a side with no model: why, as `base: ...` or `new: ...`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub reasons: Vec<String>,
}

/// The models' comparison.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Models {
    /// Workbooks by how their model changed.
    pub counts: BTreeMap<ModelStatus, usize>,
    /// The share of workbooks with a model on both sides whose model is unchanged.
    pub unchanged_share: f64,
    pub rows: Vec<ModelRow>,
}

/// How a worksheet differs between the two censuses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Status {
    /// Planned on both sides with the same query text and blockers, or blocked on both by the
    /// same blockers.
    Unchanged,
    /// Planned on both sides; its query text differs.
    QueryTextChanged,
    /// Planned only after the change.
    NewlyPlanned,
    /// Planned only before the change.
    NoLongerPlanned,
    /// The same query text, or unplanned on both sides, but its blockers differ.
    BlockersChangedOnly,
}

impl Status {
    /// Whether a worksheet of this status must be judged against a capture before the change
    /// lands.
    const fn needs_judging(self) -> bool {
        matches!(self, Self::QueryTextChanged | Self::NewlyPlanned)
    }

    const fn label(self) -> &'static str {
        match self {
            Self::Unchanged => "unchanged",
            Self::QueryTextChanged => "query text changed",
            Self::NewlyPlanned => "newly planned",
            Self::NoLongerPlanned => "no longer planned",
            Self::BlockersChangedOnly => "blockers changed only",
        }
    }
}

/// One worksheet as one census planned it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Sheet {
    name: String,
    planned: bool,
    /// The query text: its own file (`None` when it is missing), then the fused and request
    /// texts it takes part in, each sorted.
    own: Option<String>,
    fused: Vec<String>,
    requests: Vec<String>,
    blockers: BTreeSet<(String, String, String)>,
}

impl Sheet {
    fn same_text(&self, other: &Self) -> bool {
        self.differing_parts(other).is_empty()
    }

    /// Which parts of the query text differ: `own`, `fused`, `requests`.
    fn differing_parts(&self, other: &Self) -> Vec<&'static str> {
        [
            ("own", self.own != other.own),
            ("fused", self.fused != other.fused),
            ("requests", self.requests != other.requests),
        ]
        .into_iter()
        .filter_map(|(part, differs)| differs.then_some(part))
        .collect()
    }

    /// How the fused texts, then the request texts, changed from `self` to `now`, each when it
    /// did. A request change is a gained grain only when the own and fused texts are unchanged;
    /// a fused change, when the own text is.
    fn changes(&self, now: &Self) -> (Option<Change>, Option<Change>) {
        let own = self.own == now.own;
        let fused = self.fused == now.fused;
        (
            (!fused).then(|| kind::classify(&self.fused, &now.fused, own)),
            (self.requests != now.requests)
                .then(|| kind::classify(&self.requests, &now.requests, own && fused)),
        )
    }
}

/// A census's worksheets by workbook id, then worksheet id (`ws:<name>`).
type Census = BTreeMap<String, BTreeMap<String, Sheet>>;

/// One worksheet in the comparison.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Row {
    pub workbook: String,
    pub worksheet: String,
    pub status: Status,
    /// For a query text that changed: which parts did (`own`, `fused`, `requests`).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub parts: Vec<&'static str>,
    /// For fused texts that changed: how.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fused_change: Option<Change>,
    /// For request texts that changed: how.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub request_change: Option<Change>,
    /// For a worksheet to be judged: the captures found of its workbook that hold its data.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub captures: Option<Vec<PathBuf>>,
    /// For a worksheet to be judged: the other captures found of its workbook, which do not
    /// hold its data (another view of the workbook, or one where its data failed).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub other_captures: Vec<PathBuf>,
    /// For a worksheet to be judged: a capture found holds its data.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub held: Option<bool>,
}

/// The comparison, as `--json` writes it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Changed {
    pub base: PathBuf,
    pub new: PathBuf,
    pub captures: Vec<PathBuf>,
    /// Worksheets by status, over both censuses.
    pub counts: BTreeMap<Status, usize>,
    /// Worksheets whose fused texts changed, and whose request texts did, by how.
    pub fused_changes: BTreeMap<Change, usize>,
    pub request_changes: BTreeMap<Change, usize>,
    /// Worksheets to be judged (query text changed or newly planned), and in how many
    /// workbooks.
    pub changed: usize,
    pub changed_workbooks: usize,
    /// Of those, with a capture that holds the worksheet, and without one.
    pub with_capture: usize,
    pub without_capture: usize,
    /// The workbooks to be judged whose census list records no `repo`, so that their captures
    /// could only be found by an id map or by file name, not by what the capture says.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub matched_by_name: Vec<String>,
    pub rows: Vec<Row>,
    /// With `--models`: each workbook's model.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub models: Option<Models>,
}

/// Runs the command.
pub fn changed(args: &ChangedArgs) -> anyhow::Result<()> {
    let id_map = match &args.id_map {
        Some(path) => read_id_map(path)?,
        None => BTreeMap::new(),
    };
    let index = match &args.capture_index {
        Some(path) => read_capture_index(path)?,
        None => Vec::new(),
    };
    let scope = Scope {
        workbooks: args.workbooks.as_deref().map(read_workbooks).transpose()?,
        models: args.models,
    };
    let result = compare_in(
        &args.base,
        &args.new,
        &args.captures,
        &index,
        &id_map,
        &scope,
    )?;
    print!("{}", markdown(&result));
    if let Some(path) = &args.json {
        super::write_json(path, &result)?;
    }
    Ok(())
}

/// A list of census ids: one per line, `#` to the end of a line a comment.
fn read_workbooks(path: &Path) -> anyhow::Result<BTreeSet<String>> {
    let text =
        std::fs::read_to_string(path).with_context(|| format!("cannot read {}", path.display()))?;
    Ok(text
        .lines()
        .map(|line| line.split('#').next().unwrap_or_default().trim())
        .filter(|id| !id.is_empty())
        .map(str::to_owned)
        .collect())
}

/// [`compare_in`] over every workbook, without the models.
///
/// # Errors
///
/// As [`compare_in`].
#[cfg(test)]
pub fn compare(
    base: &Path,
    new: &Path,
    captures: &[PathBuf],
    index: &[(PathBuf, String)],
    id_map: &BTreeMap<String, String>,
) -> anyhow::Result<Changed> {
    compare_in(base, new, captures, index, id_map, &Scope::default())
}

/// Compares two censuses and looks up the captures of the worksheets to be judged, in the
/// directories `captures` and in `index` (each capture's path with the view URL an index
/// records for it). `id_map` maps the id a capture's file is named after to a census id; it is
/// read only for a workbook whose census list records no `repo`. `scope` restricts the
/// workbooks and adds the models' comparison.
///
/// # Errors
///
/// When a census directory holds no `runs` directory, or a plan cannot be read.
pub fn compare_in(
    base: &Path,
    new: &Path,
    captures: &[PathBuf],
    index: &[(PathBuf, String)],
    id_map: &BTreeMap<String, String>,
    scope: &Scope,
) -> anyhow::Result<Changed> {
    let started = std::time::Instant::now();
    let only = scope.workbooks.as_ref();
    let (before, after) = (load(base, only)?, load(new, only)?);
    eprintln!(
        "read the two censuses in {:.0} s",
        started.elapsed().as_secs_f64()
    );
    if let Some(only) = only {
        let absent: Vec<&String> = only
            .iter()
            .filter(|id| !before.contains_key(*id) && !after.contains_key(*id))
            .collect();
        if !absent.is_empty() {
            eprintln!(
                "{} of the {} workbooks asked for are in neither census: {}",
                absent.len(),
                only.len(),
                absent
                    .iter()
                    .map(|s| s.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            );
        }
    }
    let models = if scope.models {
        let started = std::time::Instant::now();
        let workbooks: BTreeSet<String> = before.keys().chain(after.keys()).cloned().collect();
        let models = compare_models(base, new, &workbooks)?;
        eprintln!(
            "computed the models' content ids in {:.0} s",
            started.elapsed().as_secs_f64()
        );
        Some(models)
    } else {
        None
    };
    let mut repos = list_repos(base)?;
    repos.extend(list_repos(new)?);
    let empty = BTreeMap::new();
    let mut rows = Vec::new();
    for workbook in before.keys().chain(after.keys()).collect::<BTreeSet<_>>() {
        let (b, a) = (
            before.get(workbook).unwrap_or(&empty),
            after.get(workbook).unwrap_or(&empty),
        );
        for id in b.keys().chain(a.keys()).collect::<BTreeSet<_>>() {
            let (old, now) = (b.get(id), a.get(id));
            let name = now.or(old).map(|s| s.name.clone()).unwrap_or_default();
            let (old, now) = (
                old.cloned().unwrap_or_default(),
                now.cloned().unwrap_or_default(),
            );
            let status = status(&old, &now);
            let changed = status == Status::QueryTextChanged;
            let (fused_change, request_change) = if changed {
                old.changes(&now)
            } else {
                (None, None)
            };
            rows.push(Row {
                workbook: workbook.clone(),
                worksheet: name,
                parts: if changed {
                    old.differing_parts(&now)
                } else {
                    Vec::new()
                },
                fused_change,
                request_change,
                status,
                captures: None,
                other_captures: Vec::new(),
                held: None,
            });
        }
    }
    let wanted: BTreeSet<String> = rows
        .iter()
        .filter(|r| r.status.needs_judging())
        .map(|r| r.workbook.clone())
        .collect();
    let found = find_captures(captures, index, &wanted, &repos, id_map);
    let started = std::time::Instant::now();
    let paths: Vec<&PathBuf> = found
        .values()
        .flatten()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let read = paths.len();
    let parsed = in_parallel(paths.clone(), |p| held_worksheets(p));
    let held: BTreeMap<&PathBuf, Option<Held>> = paths.into_iter().zip(parsed).collect();
    eprintln!(
        "read {read} captures of the workbooks to judge in {:.0} s",
        started.elapsed().as_secs_f64()
    );
    // A capture found through an index records another view than the index says: the index is
    // out of date, and the capture is not taken for the workbook the index's URL named.
    let mut stale = BTreeSet::new();
    for (workbook, paths) in &found {
        let Some(repo) = repos.get(workbook) else {
            continue;
        };
        for path in paths {
            if let Some(Some(h)) = held.get(path)
                && view_repo(&h.view_url) != Some(repo.as_str())
            {
                eprintln!(
                    "{} records the view {}, not one of {workbook} (`{repo}`) as the capture \
                     index says; not taken",
                    path.display(),
                    h.view_url
                );
                stale.insert((workbook.as_str(), path));
            }
        }
    }
    for row in rows.iter_mut().filter(|r| r.status.needs_judging()) {
        let paths: Vec<PathBuf> = found
            .get(&row.workbook)
            .into_iter()
            .flatten()
            .filter(|p| {
                held.get(p).is_some_and(Option::is_some)
                    && !stale.contains(&(row.workbook.as_str(), *p))
            })
            .cloned()
            .collect();
        let (holding, others): (Vec<PathBuf>, Vec<PathBuf>) = paths.into_iter().partition(|p| {
            held.get(p)
                .and_then(Option::as_ref)
                .is_some_and(|h| h.names.contains(&row.worksheet))
        });
        row.held = Some(!holding.is_empty());
        row.captures = Some(holding);
        row.other_captures = others;
    }
    let mut counts = BTreeMap::new();
    let (mut fused_changes, mut request_changes) = (BTreeMap::new(), BTreeMap::new());
    for row in &rows {
        *counts.entry(row.status).or_insert(0) += 1;
        if let Some(change) = row.fused_change {
            *fused_changes.entry(change).or_insert(0) += 1;
        }
        if let Some(change) = row.request_change {
            *request_changes.entry(change).or_insert(0) += 1;
        }
    }
    let judged: Vec<&Row> = rows.iter().filter(|r| r.status.needs_judging()).collect();
    let with_capture = judged.iter().filter(|r| r.held == Some(true)).count();
    Ok(Changed {
        base: base.to_path_buf(),
        new: new.to_path_buf(),
        captures: captures.to_vec(),
        counts,
        fused_changes,
        request_changes,
        changed: judged.len(),
        changed_workbooks: judged
            .iter()
            .map(|r| &r.workbook)
            .collect::<BTreeSet<_>>()
            .len(),
        with_capture,
        without_capture: judged.len() - with_capture,
        matched_by_name: wanted
            .iter()
            .filter(|id| !repos.contains_key(*id))
            .cloned()
            .collect(),
        rows,
        models,
    })
}

fn status(old: &Sheet, now: &Sheet) -> Status {
    match (old.planned, now.planned) {
        (true, true) if !old.same_text(now) => Status::QueryTextChanged,
        (false, true) => Status::NewlyPlanned,
        (true, false) => Status::NoLongerPlanned,
        _ if old.blockers != now.blockers => Status::BlockersChangedOnly,
        _ => Status::Unchanged,
    }
}

/// The `runs` directory of a census given as its directory or as `runs` itself.
fn runs_dir(dir: &Path) -> anyhow::Result<PathBuf> {
    let runs = dir.join("runs");
    if runs.is_dir() {
        return Ok(runs);
    }
    if dir.file_name().is_some_and(|n| n == "runs") && dir.is_dir() {
        return Ok(dir.to_path_buf());
    }
    bail!(
        "{} is not a census directory: it holds no runs directory",
        dir.display()
    )
}

/// Every worksheet of every workbook a census planned, from `runs/<id>/plan/<plan>/`, or of the
/// workbooks `only` names. The workbooks are read on [`READERS`] threads: a census's plans are
/// hundreds of megabytes.
fn load(dir: &Path, only: Option<&BTreeSet<String>>) -> anyhow::Result<Census> {
    let runs = runs_dir(dir)?;
    let workbooks = workbook_dirs(&runs, only)?;
    in_parallel(workbooks, |workbook| {
        let id = workbook.file_name().unwrap_or_default().to_string_lossy();
        let mut sheets = BTreeMap::new();
        let plans = workbook.join("plan");
        if plans.is_dir() {
            for plan in sorted_dirs(&plans)? {
                let path = plan.join("plan.json");
                if path.is_file() {
                    read_plan(&plan, &path, &mut sheets)?;
                }
            }
        }
        Ok((id.into_owned(), sheets))
    })
    .into_iter()
    .collect()
}

fn sorted_dirs(dir: &Path) -> anyhow::Result<Vec<PathBuf>> {
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(dir)
        .with_context(|| format!("cannot read {}", dir.display()))?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    dirs.sort();
    Ok(dirs)
}

/// The workbook directories under a census's `runs`, or those of the workbooks `only` names.
fn workbook_dirs(runs: &Path, only: Option<&BTreeSet<String>>) -> anyhow::Result<Vec<PathBuf>> {
    let mut dirs = sorted_dirs(runs)?;
    if let Some(only) = only {
        dirs.retain(|d| {
            d.file_name()
                .is_some_and(|n| only.contains(n.to_string_lossy().as_ref()))
        });
    }
    Ok(dirs)
}

/// The staging id and run the models' content ids are computed for: one staged copy for both
/// censuses, so that the ids differ only where the plans do.
const CENSUS_STAGING: (&str, &str) = ("census", "census");

/// The parts of a census's `plan.json` a model is made from.
#[derive(serde::Deserialize)]
struct ModelPlan {
    workbook: rfm_ir::NodeId,
    #[serde(default)]
    designs: Vec<rfm_ir::plan::PhysicalDesign>,
}

/// The content ids of each workbook's model in the census at `dir`, or why it has none.
fn model_ids(
    dir: &Path,
    workbooks: &BTreeSet<String>,
) -> anyhow::Result<BTreeMap<String, Result<ModelIds, String>>> {
    let runs = runs_dir(dir)?;
    let ids: Vec<&String> = workbooks.iter().collect();
    let computed = in_parallel(ids.clone(), |id| -> Result<ModelIds, String> {
        let plans = runs.join(id).join("plan");
        if !runs.join(id).is_dir() {
            return Err("not in the census".to_owned());
        }
        let paths: Vec<PathBuf> = sorted_dirs(&plans)
            .unwrap_or_default()
            .into_iter()
            .map(|p| p.join("plan.json"))
            .filter(|p| p.is_file())
            .collect();
        if paths.is_empty() {
            return Err("no plan".to_owned());
        }
        let mut workbook = None;
        let mut designs = Vec::new();
        for path in paths {
            let bytes = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
            let plan: ModelPlan =
                serde_json::from_slice(&bytes).map_err(|e| format!("{}: {e}", path.display()))?;
            workbook.get_or_insert(plan.workbook);
            designs.extend(plan.designs);
        }
        let workbook = workbook.ok_or_else(|| "no plan".to_owned())?;
        let source = rfm_model::DirectLakeSource {
            workspace_id: "workspace".to_owned(),
            lakehouse_id: "lakehouse".to_owned(),
        };
        let (staging, run) = CENSUS_STAGING;
        rfm_pipeline::content::content_ids(
            &workbook,
            &designs,
            staging,
            run,
            &BTreeMap::new(),
            source,
        )
        .map(|ids| ModelIds {
            tables: ids.tables,
            model: ids.model,
        })
        .map_err(|e| e.to_string())
    });
    Ok(ids.into_iter().cloned().zip(computed).collect())
}

/// Each workbook's model in both censuses, by its content ids.
fn compare_models(base: &Path, new: &Path, workbooks: &BTreeSet<String>) -> anyhow::Result<Models> {
    let (before, after) = (model_ids(base, workbooks)?, model_ids(new, workbooks)?);
    let missing = || Err("not in the census".to_owned());
    let mut rows = Vec::new();
    for workbook in workbooks {
        let old = before.get(workbook).cloned().unwrap_or_else(missing);
        let now = after.get(workbook).cloned().unwrap_or_else(missing);
        let status = match (&old, &now) {
            (Ok(o), Ok(n)) if o == n => ModelStatus::Unchanged,
            (Ok(o), Ok(n)) if o.tables == n.tables => ModelStatus::DefinitionOnly,
            (Ok(_), Ok(_)) => ModelStatus::TablesChanged,
            _ => ModelStatus::NoModel,
        };
        let reasons = [("base", &old), ("new", &now)]
            .into_iter()
            .filter_map(|(side, ids)| ids.as_ref().err().map(|e| format!("{side}: {e}")))
            .collect();
        rows.push(ModelRow {
            workbook: workbook.clone(),
            status,
            base: old.ok(),
            new: now.ok(),
            reasons,
        });
    }
    let mut counts = BTreeMap::new();
    for row in &rows {
        *counts.entry(row.status).or_insert(0) += 1;
    }
    let count = |s| counts.get(&s).copied().unwrap_or(0);
    let both = rows.len() - count(ModelStatus::NoModel);
    #[allow(clippy::cast_precision_loss)]
    let unchanged_share = if both == 0 {
        0.0
    } else {
        count(ModelStatus::Unchanged) as f64 / both as f64
    };
    Ok(Models {
        counts,
        unchanged_share,
        rows,
    })
}

/// The parts of a census's `plan.json` that `census changed` compares; the rest (the queries'
/// trees, the designs: most of the file) is skipped without being built into values.
#[derive(serde::Deserialize)]
struct PlanFile {
    #[serde(default)]
    worksheets: Vec<PlanSheet>,
    #[serde(default)]
    fused: Vec<PlanFused>,
    #[serde(default)]
    requests: Vec<Value>,
}

#[derive(serde::Deserialize)]
struct PlanSheet {
    #[serde(default)]
    worksheet: Option<String>,
    #[serde(default)]
    name: Option<String>,
    /// Present, and not null, when the worksheet is planned.
    #[serde(default)]
    query: Option<serde::de::IgnoredAny>,
    #[serde(default)]
    blockers: Vec<Value>,
}

#[derive(serde::Deserialize)]
struct PlanFused {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    members: Vec<PlanMember>,
}

#[derive(serde::Deserialize)]
struct PlanMember {
    #[serde(default)]
    worksheet: Option<String>,
}

fn read_plan(dir: &Path, path: &Path, sheets: &mut BTreeMap<String, Sheet>) -> anyhow::Result<()> {
    let plan: PlanFile = super::read_json(path)?;
    let queries = dir.join("queries");
    let text = |relative: &str| std::fs::read_to_string(queries.join(relative)).ok();
    let list = |value: &Value| value.as_array().cloned().unwrap_or_default();
    // The fused queries: name, members, text.
    let fused: Vec<(String, BTreeSet<String>, Option<String>)> = plan
        .fused
        .into_iter()
        .map(|group| {
            let name = group.name.unwrap_or_default();
            let members = group
                .members
                .into_iter()
                .filter_map(|m| m.worksheet)
                .collect();
            let text = text(&format!("fused/{name}.dax"));
            (name, members, text)
        })
        .collect();
    // The saved requests: the worksheets that issue them, text.
    let requests: Vec<(BTreeSet<String>, String)> = plan
        .requests
        .iter()
        .flat_map(|dashboard| list(&dashboard["requests"]))
        .filter_map(|request| {
            let name = request["name"].as_str()?;
            let text = text(&format!("requests/{name}.dax"))?;
            let issuers = list(&request["issuers"])
                .iter()
                .flat_map(|issuer| match issuer["kind"].as_str() {
                    Some("worksheet") => issuer["worksheet"]
                        .as_str()
                        .map(|w| vec![w.to_owned()])
                        .unwrap_or_default(),
                    Some("fused") => fused
                        .iter()
                        .filter(|(n, _, _)| Some(n.as_str()) == issuer["fused"].as_str())
                        .flat_map(|(_, members, _)| members.iter().cloned())
                        .collect(),
                    _ => Vec::new(),
                })
                .collect();
            Some((issuers, text))
        })
        .collect();
    let mut used = BTreeSet::new();
    for sheet in plan.worksheets {
        let name = sheet.name.unwrap_or_default();
        let slug = rfm_pipeline::run::unique_slug(&name, &mut used);
        let id = sheet.worksheet.unwrap_or_default();
        let planned = sheet.query.is_some();
        let mut own_fused: Vec<String> = fused
            .iter()
            .filter(|(_, members, _)| members.contains(&id))
            .map(|(name, _, text)| {
                text.clone()
                    .unwrap_or_else(|| format!("(no file for {name})"))
            })
            .collect();
        own_fused.sort();
        let mut own_requests: Vec<String> = requests
            .iter()
            .filter(|(issuers, _)| issuers.contains(&id))
            .map(|(_, text)| text.clone())
            .collect();
        own_requests.sort();
        let blockers = sheet
            .blockers
            .iter()
            .map(|b| {
                let s = |key: &str| b[key].as_str().unwrap_or_default().to_owned();
                (s("code"), s("construct"), s("node"))
            })
            .collect();
        sheets.insert(
            id,
            Sheet {
                own: planned.then(|| text(&format!("{slug}.dax"))).flatten(),
                name,
                planned,
                fused: own_fused,
                requests: own_requests,
                blockers,
            },
        );
    }
    Ok(())
}

/// The captures of the workbooks `ids`, by census id: those `index` lists, with the view URL it
/// records, and those under `dirs` (recursively) that it does not list.
///
/// A file under `dirs` is a capture when it starts as one does: `schemaVersion`, then a `source`
/// with a `viewUrl`. A capture belongs to the workbook whose `repo` (`repos`, from the census
/// list) its view URL names, whatever the file is called. Only a workbook whose list records no
/// `repo` is found by name: through `id_map`, else by a file named `<id>.json` or
/// `<id>.<anything>.json` (an id that is the start of another id never takes that one's files);
/// and never by a capture whose view URL names another census workbook.
fn find_captures(
    dirs: &[PathBuf],
    index: &[(PathBuf, String)],
    ids: &BTreeSet<String>,
    repos: &BTreeMap<String, String>,
    id_map: &BTreeMap<String, String>,
) -> BTreeMap<String, Vec<PathBuf>> {
    let by_repo: BTreeMap<&str, &str> = repos
        .iter()
        .map(|(id, repo)| (repo.as_str(), id.as_str()))
        .collect();
    let mut found: BTreeMap<String, Vec<PathBuf>> = BTreeMap::new();
    let probed = if dirs.is_empty() {
        Vec::new()
    } else {
        let indexed: BTreeSet<String> = index.iter().map(|(p, _)| path_key(p)).collect();
        let started = std::time::Instant::now();
        let files: Vec<PathBuf> = json_files(dirs)
            .into_iter()
            .filter(|p| !indexed.contains(&path_key(p)))
            .collect();
        let listed = started.elapsed().as_secs_f64();
        let count = files.len();
        let probed = in_parallel(files, |path| {
            capture_view_url(path).map(|url| (path.clone(), url))
        });
        eprintln!(
            "listed {count} JSON files under the capture directories that may be captures and \
             are not in a capture index in {listed:.0} s, read their first keys in {:.0} s",
            started.elapsed().as_secs_f64() - listed
        );
        probed
    };
    for (path, url) in index.iter().cloned().chain(probed.into_iter().flatten()) {
        let owner = match view_repo(&url).and_then(|repo| by_repo.get(repo)) {
            Some(id) => Some((*id).to_owned()),
            None => path
                .file_name()
                .and_then(|n| n.to_str())
                .and_then(|n| n.strip_suffix(".json"))
                .and_then(|stem| named_id(stem, ids, repos, id_map)),
        };
        if let Some(id) = owner.filter(|id| ids.contains(id)) {
            found.entry(id).or_default().push(path);
        }
    }
    for paths in found.values_mut() {
        paths.sort();
        paths.dedup_by(|a, b| path_key(a) == path_key(b));
    }
    found
}

/// A path as compared with another to find a file listed twice: made absolute, and on Windows
/// without regard to case.
fn path_key(path: &Path) -> String {
    let path = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let text = path.to_string_lossy();
    if cfg!(windows) {
        text.to_lowercase()
    } else {
        text.into_owned()
    }
}

/// How many threads read the capture directories. Reading them is bound by the time each file
/// takes to open, not by the processor: a wave's directories hold tens of thousands of files.
const READERS: usize = 6;

/// Applies `f` to every item on [`READERS`] threads; the results in the items' order.
fn in_parallel<T: Sync, R: Send>(items: Vec<T>, f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let chunk = items.len().div_ceil(READERS).max(1);
    std::thread::scope(|scope| {
        let f = &f;
        let workers: Vec<_> = items
            .chunks(chunk)
            .map(|part| scope.spawn(move || part.iter().map(f).collect::<Vec<R>>()))
            .collect();
        workers
            .into_iter()
            .flat_map(|w| w.join().unwrap_or_else(|e| std::panic::resume_unwind(e)))
            .collect()
    })
}

/// Every `.json` file under `dirs`, recursively, that may be a capture: not one whose name
/// says it is not ([`never_a_capture`]), and none under a `node_modules` directory (a built
/// app's packages) or a run directory, one that holds `scorecard.json` (a run reads its capture
/// where it is and writes none into its own directory, which holds thousands of files).
fn json_files(dirs: &[PathBuf]) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut level: Vec<PathBuf> = dirs.to_vec();
    while !level.is_empty() {
        let listed = in_parallel(level, |dir| {
            let mut subdirs = Vec::new();
            let mut json = Vec::new();
            for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                let Ok(kind) = entry.file_type() else {
                    continue;
                };
                let name = entry.file_name();
                let name = name.to_string_lossy();
                if kind.is_dir() {
                    if name != "node_modules" {
                        subdirs.push(entry.path());
                    }
                } else if name == "scorecard.json" {
                    return (Vec::new(), Vec::new());
                } else if name.ends_with(".json") && !never_a_capture(&name) {
                    json.push(entry.path());
                }
            }
            (subdirs, json)
        });
        level = Vec::new();
        for (subdirs, json) in listed {
            level.extend(subdirs);
            files.extend(json);
        }
    }
    files
}

/// A file name that is never a capture's: one the tool writes beside a capture (its evidence,
/// its stamp, a scenarios file), a report or plan the tool writes, or a package's manifest. A
/// capture may be named anything else, `*.stdout.json` included (a capture command's output).
fn never_a_capture(name: &str) -> bool {
    const NAMES: [&str; 8] = [
        "plan.json",
        "diagnostics.json",
        "conformance.json",
        "portfolio.json",
        "truth.json",
        "package.json",
        "package-lock.json",
        "tsconfig.json",
    ];
    const SUFFIXES: [&str; 7] = [
        ".evidence.json",
        ".stamp.json",
        ".taking.json",
        "-scenarios.json",
        ".scenarios.json",
        ".conformance.json",
        ".prettierrc.json",
    ];
    NAMES.contains(&name)
        || SUFFIXES.iter().any(|s| name.ends_with(s))
        || (name.starts_with("tsconfig.") && name.ends_with(".json"))
}

/// A capture index's captures, each with the view URL it records: `{"captures": [{"capture":
/// <path>, "viewUrl": <url>}]}`, other fields ignored. A relative path is resolved against the
/// index's directory or the nearest of its ancestors where the file exists (an index kept in a
/// subdirectory may give paths from the root of the tree it indexes); a path found nowhere is
/// reported and left out.
///
/// # Errors
///
/// When the index cannot be read, or is not of that shape.
fn read_capture_index(path: &Path) -> anyhow::Result<Vec<(PathBuf, String)>> {
    let index: Value = super::read_json(path)?;
    let Some(rows) = index["captures"].as_array() else {
        bail!(
            "{} is not a capture index: it has no `captures` array",
            path.display()
        );
    };
    let dir = std::path::absolute(path)?
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_default();
    let mut captures = Vec::new();
    let mut missing = Vec::new();
    for (i, row) in rows.iter().enumerate() {
        let (Some(capture), Some(url)) = (row["capture"].as_str(), row["viewUrl"].as_str()) else {
            bail!(
                "{}: capture {i} has no `capture` path or no `viewUrl`",
                path.display()
            );
        };
        // By components, so that a path written with `/` is joined with the platform's separator.
        let relative: PathBuf = Path::new(capture).components().collect();
        let resolved = if relative.is_absolute() {
            relative.is_file().then_some(relative)
        } else {
            dir.ancestors()
                .map(|a| a.join(&relative))
                .find(|p| p.is_file())
        };
        match resolved {
            Some(file) => captures.push((file, url.to_owned())),
            None => missing.push(capture),
        }
    }
    if !missing.is_empty() {
        eprintln!(
            "{}: {} of its {} captures are not found, left out: {}",
            path.display(),
            missing.len(),
            rows.len(),
            missing.join(", ")
        );
    }
    Ok(captures)
}

/// The workbook of `ids` without a recorded `repo` that a capture's file stem names, through
/// `id_map` or as itself: `a.b.c` may be `a.b.c`, `a.b` or `a`, and the longest wins.
fn named_id(
    stem: &str,
    ids: &BTreeSet<String>,
    repos: &BTreeMap<String, String>,
    id_map: &BTreeMap<String, String>,
) -> Option<String> {
    let mut candidate = Some(stem);
    while let Some(c) = candidate {
        let named = [id_map.get(c).map(String::as_str), Some(c)];
        if let Some(id) = named
            .into_iter()
            .flatten()
            .find(|id| ids.contains(*id) && !repos.contains_key(*id))
        {
            return Some(id.to_owned());
        }
        candidate = c.rsplit_once('.').map(|(head, _)| head);
    }
    None
}

/// The workbook a view URL names: the path segment after `/views/` (also behind a `#/` or a
/// `/t/<site>/` of a server) or after `/viz/` (a Tableau Public profile's address).
fn view_repo(url: &str) -> Option<&str> {
    ["/views/", "/viz/"].iter().find_map(|marker| {
        let (_, rest) = url.split_once(marker)?;
        let repo = rest.split(['/', '?', '#']).next()?;
        (!repo.is_empty()).then_some(repo)
    })
}

/// A capture's `source.viewUrl`. A capture is written with `schemaVersion` and then `source`
/// first, so the rest of it (megabytes of rows) is not read; a capture whose keys were
/// rewritten in another order is read up to `source`. A file whose keys are not a capture's is
/// left at its first such key.
fn capture_view_url(path: &Path) -> Option<String> {
    use serde::de::{DeserializeSeed, Deserializer, IgnoredAny, MapAccess, Visitor};

    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Source {
        view_url: String,
    }

    struct Head<'a>(&'a mut Option<String>);

    impl<'de> DeserializeSeed<'de> for Head<'_> {
        type Value = ();
        fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
            deserializer.deserialize_map(self)
        }
    }

    impl<'de> Visitor<'de> for Head<'_> {
        type Value = ();
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("a capture")
        }
        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
            while let Some(key) = map.next_key::<String>()? {
                match key.as_str() {
                    "source" => {
                        *self.0 = Some(map.next_value::<Source>()?.view_url);
                        return Ok(());
                    }
                    "schemaVersion" | "provenance" | "timings" | "parameters" | "scenarios"
                    | "diagnostics" | "evidence" => {
                        map.next_value::<IgnoredAny>()?;
                    }
                    _ => return Ok(()),
                }
            }
            Ok(())
        }
    }

    let file = std::fs::File::open(path).ok()?;
    let mut deserializer =
        serde_json::Deserializer::from_reader(std::io::BufReader::with_capacity(8192, file));
    let mut url = None;
    // Stopping inside the object makes the deserializer report an unclosed map once the
    // visitor returns; what the visitor read by then is the answer.
    let _ = Head(&mut url).deserialize(&mut deserializer);
    url
}

/// Each census workbook's Tableau Public name, `repo`, from `list.json` beside `runs`; empty
/// when there is no list (or it records no `repo`, as for a census built from a folder).
fn list_repos(dir: &Path) -> anyhow::Result<BTreeMap<String, String>> {
    let runs = runs_dir(dir)?;
    let path = runs.parent().unwrap_or(&runs).join("list.json");
    if !path.is_file() {
        return Ok(BTreeMap::new());
    }
    let list: Value = super::read_json(&path)?;
    Ok(list["entries"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|e| {
            let (id, repo) = (e["id"].as_str()?, e["repo"].as_str()?);
            (!id.is_empty() && !repo.is_empty()).then(|| (id.to_owned(), repo.to_owned()))
        })
        .collect())
}

/// An id map: rows `{"workbook": <id a capture's file is named after>, "workbookId": <census
/// id>}`, other fields ignored, so that a fleet truth file serves as one.
fn read_id_map(path: &Path) -> anyhow::Result<BTreeMap<String, String>> {
    let rows: Value = super::read_json(path)?;
    let Some(rows) = rows.as_array() else {
        bail!("{} is not a JSON array of rows", path.display());
    };
    let mut map = BTreeMap::new();
    for row in rows {
        let (Some(from), Some(to)) = (row["workbook"].as_str(), row["workbookId"].as_str()) else {
            continue;
        };
        if let Some(earlier) = map.insert(from.to_owned(), to.to_owned())
            && earlier != to
        {
            bail!(
                "{} maps `{from}` to both `{earlier}` and `{to}`",
                path.display()
            );
        }
    }
    Ok(map)
}

/// What a capture says of itself: the view it was taken from and the worksheets whose data it
/// holds.
struct Held {
    view_url: String,
    names: BTreeSet<String>,
}

/// The view a capture was taken from and the names of the worksheets whose data it holds;
/// `None` when the file is not a capture (an evidence file, a log, a capture of an older
/// format).
fn held_worksheets(path: &Path) -> Option<Held> {
    let bytes = std::fs::read(path).ok()?;
    let capture: OracleCapture = serde_json::from_slice(&bytes).ok()?;
    let names = capture
        .scenarios
        .iter()
        .flat_map(|s| &s.sheets)
        .flat_map(|s| &s.worksheets)
        .filter(|w| w.data.captured().is_some())
        .map(|w| w.name.clone())
        .collect();
    Some(Held {
        view_url: capture.source.view_url,
        names,
    })
}

/// The table, grouped by workbook (workbooks with nothing but unchanged worksheets are counted,
/// not listed), then the counts and the summary line.
fn markdown(c: &Changed) -> String {
    let mut out = String::new();
    let mut by_workbook: BTreeMap<&str, Vec<&Row>> = BTreeMap::new();
    for row in &c.rows {
        by_workbook.entry(&row.workbook).or_default().push(row);
    }
    let mut quiet = 0;
    for (workbook, rows) in &by_workbook {
        let listed: Vec<&&Row> = rows
            .iter()
            .filter(|r| r.status != Status::Unchanged)
            .collect();
        if listed.is_empty() {
            quiet += 1;
            continue;
        }
        let _ = writeln!(
            out,
            "### {workbook}\n\n{} worksheets, {} unchanged.\n\n\
             | Worksheet | Status | Captures holding it | Other captures of the workbook |\n\
             |---|---|---|---|",
            rows.len(),
            rows.len() - listed.len()
        );
        let list = |paths: &[PathBuf]| {
            paths
                .iter()
                .map(|p| format!("`{}`", p.display()))
                .collect::<Vec<_>>()
                .join(", ")
        };
        for row in listed {
            let (capture, others) = match &row.captures {
                Some(paths) if paths.is_empty() => ("none".to_owned(), list(&row.other_captures)),
                Some(paths) => (list(paths), list(&row.other_captures)),
                None => (String::new(), String::new()),
            };
            let status = if row.parts.is_empty() {
                row.status.label().to_owned()
            } else {
                let parts: Vec<String> = row
                    .parts
                    .iter()
                    .map(|part| {
                        let change = match *part {
                            "fused" => row.fused_change,
                            "requests" => row.request_change,
                            _ => None,
                        };
                        change.map_or_else(
                            || (*part).to_owned(),
                            |c| format!("{part}: {}", c.label()),
                        )
                    })
                    .collect();
                format!("{} ({})", row.status.label(), parts.join(", "))
            };
            let _ = writeln!(
                out,
                "| {} | {status} | {capture} | {others} |",
                row.worksheet.replace('|', "\\|"),
            );
        }
        out.push('\n');
    }
    let _ = writeln!(
        out,
        "{} workbooks, {quiet} of them with every worksheet unchanged. Worksheets: {}.",
        by_workbook.len(),
        c.counts
            .iter()
            .map(|(status, n)| format!("{} {n}", status.label()))
            .collect::<Vec<_>>()
            .join(", ")
    );
    for (part, changes) in [("fused", &c.fused_changes), ("request", &c.request_changes)] {
        if !changes.is_empty() {
            let _ = writeln!(
                out,
                "Worksheets whose {part} texts changed: {}.",
                changes
                    .iter()
                    .map(|(change, n)| format!("{} {n}", change.label()))
                    .collect::<Vec<_>>()
                    .join(", ")
            );
        }
    }
    if !c.matched_by_name.is_empty() {
        let _ = writeln!(
            out,
            "\nThe census list records no Tableau Public name (`repo`) for {} of the workbooks \
             to judge ({}), so their captures were found by file name or `--id-map`, not by \
             the view URL the capture records; a list entry with the `repo` the view URL names \
             (`/views/<repo>/`) is what would make the match sure.\n",
            c.matched_by_name.len(),
            c.matched_by_name.join(", ")
        );
    }
    let _ = writeln!(
        out,
        "changed {} in {} workbooks: {} with a capture that holds the worksheet, {} without",
        c.changed, c.changed_workbooks, c.with_capture, c.without_capture
    );
    if let Some(models) = &c.models {
        out.push_str(&models_markdown(models));
    }
    out
}

/// The models' table (workbooks whose model changed) and their counts.
fn models_markdown(m: &Models) -> String {
    let mut out = String::from(
        "\n### Models\n\n| Workbook | Model | Table set id | Model id |\n|---|---|---|---|\n",
    );
    let ids = |row: &ModelRow, pick: fn(&ModelIds) -> &str| match (&row.base, &row.new) {
        (Some(b), Some(n)) if pick(b) == pick(n) => format!("`{}`", pick(n)),
        (b, n) => format!(
            "`{}` → `{}`",
            b.as_ref().map_or("none", pick),
            n.as_ref().map_or("none", pick)
        ),
    };
    for row in m.rows.iter().filter(|r| r.status != ModelStatus::Unchanged) {
        let mut status = row.status.label().to_owned();
        if !row.reasons.is_empty() {
            let _ = write!(status, " ({})", row.reasons.join("; ").replace('|', "\\|"));
        }
        let _ = writeln!(
            out,
            "| {} | {status} | {} | {} |",
            row.workbook,
            ids(row, |i| &i.tables),
            ids(row, |i| &i.model),
        );
    }
    let count = |s| m.counts.get(&s).copied().unwrap_or(0);
    let _ = writeln!(
        out,
        "\nmodels of {} workbooks: {} unchanged, {} definition only, {} tables changed, {} with \
         no model on a side; unchanged share of those with a model on both sides {:.1}%",
        m.rows.len(),
        count(ModelStatus::Unchanged),
        count(ModelStatus::DefinitionOnly),
        count(ModelStatus::TablesChanged),
        count(ModelStatus::NoModel),
        m.unchanged_share * 100.0
    );
    out
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::path::Path;

    use serde_json::json;

    use super::{Change, ModelStatus, Status, compare, markdown};

    /// Writes one workbook's plan into a census at `dir`: `sheets` are (name, planned, own text,
    /// blocker construct), `fused` (name, member names, text), `requests` (name, issuing
    /// worksheet, text).
    fn workbook(
        dir: &Path,
        id: &str,
        sheets: &[(&str, bool, &str, &str)],
        fused: &[(&str, &[&str], &str)],
        requests: &[(&str, &str, &str)],
    ) {
        let plan = dir.join("runs").join(id).join("plan").join(id);
        let queries = plan.join("queries");
        std::fs::create_dir_all(queries.join("fused")).unwrap();
        std::fs::create_dir_all(queries.join("requests")).unwrap();
        let mut used = std::collections::BTreeSet::new();
        let worksheets: Vec<_> = sheets
            .iter()
            .map(|(name, planned, text, blocker)| {
                let slug = rfm_pipeline::run::unique_slug(name, &mut used);
                if *planned {
                    std::fs::write(queries.join(format!("{slug}.dax")), text).unwrap();
                    json!({"worksheet": format!("ws:{name}"), "name": name, "query": {}})
                } else {
                    json!({"worksheet": format!("ws:{name}"), "name": name, "blockers": [
                        {"code": "PLN0001", "construct": blocker, "node": "n", "message": text}
                    ]})
                }
            })
            .collect();
        let fused: Vec<_> = fused
            .iter()
            .map(|(name, members, text)| {
                std::fs::write(queries.join("fused").join(format!("{name}.dax")), text).unwrap();
                json!({"name": name, "members": members.iter()
                    .map(|m| json!({"worksheet": format!("ws:{m}")})).collect::<Vec<_>>()})
            })
            .collect();
        let requests: Vec<_> = requests
            .iter()
            .map(|(name, issuer, text)| {
                std::fs::write(queries.join("requests").join(format!("{name}.dax")), text).unwrap();
                let issuer = issuer.strip_prefix("fused:").map_or_else(
                    || json!({"kind": "worksheet", "worksheet": format!("ws:{issuer}")}),
                    |f| json!({"kind": "fused", "fused": f}),
                );
                json!({"name": name, "issuers": [issuer]})
            })
            .collect();
        let plan_json = json!({"worksheets": worksheets, "fused": fused,
            "requests": [{"dashboard": "db:D", "requests": requests}]});
        std::fs::write(plan.join("plan.json"), plan_json.to_string()).unwrap();
    }

    /// A capture holding the data of `held` and, failed, of `failed`: the committed map
    /// capture with its worksheets replaced.
    fn capture(path: &Path, held: &[&str], failed: &[&str]) {
        let template = Path::new(env!("CARGO_MANIFEST_DIR")).join("../corpus/maps/capture.json");
        let mut value: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(template).unwrap()).unwrap();
        let first = value["scenarios"][0]["sheets"][0]["worksheets"][0].clone();
        let sheet = |name: &&str, ok: bool| {
            let mut sheet = first.clone();
            sheet["name"] = json!(name);
            if !ok {
                sheet["data"] = json!({"status": "failed", "reason": "timeout", "message": "m"});
            }
            sheet
        };
        let worksheets: Vec<_> = held
            .iter()
            .map(|n| sheet(n, true))
            .chain(failed.iter().map(|n| sheet(n, false)))
            .collect();
        value["scenarios"][0]["sheets"][0]["worksheets"] = json!(worksheets);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, value.to_string()).unwrap();
    }

    #[test]
    fn each_worksheet_has_one_status_and_those_to_judge_say_whether_a_capture_holds_them() {
        let (base, new, caps) = (
            tempfile::tempdir().unwrap(),
            tempfile::tempdir().unwrap(),
            tempfile::tempdir().unwrap(),
        );
        // Workbook `w`: A unchanged; B's own text changes; C and D are fused, and only the
        // fused text changes; E plans; F no longer plans; G stays blocked by another cause;
        // H's request text changes; I's fused query is renumbered with the same text; J's
        // request gains a statement.
        workbook(
            base.path(),
            "w",
            &[
                ("A", true, "a", ""),
                ("B", true, "b", ""),
                ("C", true, "c", ""),
                ("D", true, "d", ""),
                ("E", false, "", "x"),
                ("F", true, "f", ""),
                ("G", false, "", "x"),
                ("H", true, "h", ""),
                ("I", true, "i", ""),
                ("J", true, "j", ""),
            ],
            &[("fused-1", &["C", "D"], "cd"), ("fused-2", &["I"], "i2")],
            &[
                ("request-1", "H", "rh"),
                ("request-2", "J", "EVALUATE\n    j\n"),
            ],
        );
        workbook(
            new.path(),
            "w",
            &[
                ("A", true, "a", ""),
                ("B", true, "b changed", ""),
                ("C", true, "c", ""),
                ("D", true, "d", ""),
                ("E", true, "e", ""),
                ("F", false, "", "x"),
                ("G", false, "", "y"),
                ("H", true, "h", ""),
                ("I", true, "i", ""),
                ("J", true, "j", ""),
            ],
            &[
                ("fused-1", &["I"], "i2"),
                ("fused-2", &["C", "D"], "cd changed"),
            ],
            &[
                ("request-1", "H", "rh changed"),
                ("request-2", "J", "EVALUATE\n    k\nEVALUATE\n    j\n"),
            ],
        );
        // Workbook `w-2` (whose id `w` starts): unchanged but for one newly planned worksheet.
        workbook(base.path(), "w-2", &[("K", false, "", "x")], &[], &[]);
        workbook(new.path(), "w-2", &[("K", true, "k", "")], &[], &[]);
        // `w`'s capture holds B and C; D's data failed; `w.evidence.json` is not a capture;
        // nothing of `w-2` is captured, though `w-2`'s id starts with `w`.
        capture(
            &caps.path().join("wave").join("w.json"),
            &["B", "C"],
            &["D"],
        );
        // A second view of `w` that holds only J: J is listed with it, and B with the first.
        capture(
            &caps.path().join("wave").join("w.tooltip.json"),
            &["J"],
            &[],
        );
        std::fs::write(caps.path().join("w.evidence.json"), "{}").unwrap();

        let c = compare(
            base.path(),
            new.path(),
            &[caps.path().to_path_buf()],
            &[],
            &BTreeMap::new(),
        )
        .unwrap();
        let status = |wb: &str, ws: &str| {
            let row = c
                .rows
                .iter()
                .find(|r| r.workbook == wb && r.worksheet == ws)
                .unwrap();
            (row.status, row.held)
        };
        assert_eq!(status("w", "A"), (Status::Unchanged, None));
        assert_eq!(status("w", "B"), (Status::QueryTextChanged, Some(true)));
        assert_eq!(status("w", "C"), (Status::QueryTextChanged, Some(true)));
        assert_eq!(status("w", "D"), (Status::QueryTextChanged, Some(false)));
        assert_eq!(status("w", "E"), (Status::NewlyPlanned, Some(false)));
        assert_eq!(status("w", "F"), (Status::NoLongerPlanned, None));
        assert_eq!(status("w", "G"), (Status::BlockersChangedOnly, None));
        assert_eq!(status("w", "H"), (Status::QueryTextChanged, Some(false)));
        assert_eq!(
            status("w", "I"),
            (Status::Unchanged, None),
            "renumbered only"
        );
        assert_eq!(status("w", "J"), (Status::QueryTextChanged, Some(true)));
        assert_eq!(status("w-2", "K"), (Status::NewlyPlanned, Some(false)));
        let change = |ws: &str| {
            let row = c.rows.iter().find(|r| r.worksheet == ws).unwrap();
            (row.fused_change, row.request_change)
        };
        assert_eq!(change("B"), (None, None));
        assert_eq!(change("C"), (Some(Change::Other), None));
        assert_eq!(change("H"), (None, Some(Change::Other)));
        assert_eq!(change("J"), (None, Some(Change::GainedStatements)));
        assert_eq!(
            (c.fused_changes.clone(), c.request_changes.clone()),
            (
                BTreeMap::from([(Change::Other, 2)]),
                BTreeMap::from([(Change::GainedStatements, 1), (Change::Other, 1)])
            )
        );
        let held_by = |ws: &str| {
            let row = c.rows.iter().find(|r| r.worksheet == ws).unwrap();
            let names = |paths: &[std::path::PathBuf]| -> Vec<String> {
                paths
                    .iter()
                    .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
                    .collect()
            };
            (
                names(row.captures.as_deref().unwrap_or_default()),
                names(&row.other_captures),
            )
        };
        let (first, second) = ("w.json".to_owned(), "w.tooltip.json".to_owned());
        assert_eq!(held_by("B"), (vec![first.clone()], vec![second.clone()]));
        assert_eq!(held_by("J"), (vec![second.clone()], vec![first.clone()]));
        assert_eq!(held_by("D"), (Vec::new(), vec![first, second]));
        assert!(
            c.rows
                .iter()
                .filter(|r| r.workbook == "w-2")
                .all(|r| r.captures.as_ref().is_none_or(Vec::is_empty))
        );
        assert_eq!((c.changed, c.changed_workbooks), (7, 2));
        assert_eq!((c.with_capture, c.without_capture), (3, 4));

        let text = markdown(&c);
        assert!(
            text.ends_with(
                "changed 7 in 2 workbooks: 3 with a capture that holds the worksheet, 4 without\n"
            ),
            "{text}"
        );
        assert!(
            text.contains("### w\n\n10 worksheets, 2 unchanged."),
            "{text}"
        );
        let line = |start: &str| {
            text.lines()
                .find(|l| l.starts_with(start))
                .unwrap_or_default()
                .to_owned()
        };
        let e = line("| E |");
        assert!(
            e.starts_with("| E | newly planned | none | `") && e.ends_with("w.tooltip.json` |"),
            "a capture of the workbook that lacks the worksheet: {text}"
        );
        assert!(
            text.contains("### w-2\n\n1 worksheets, 0 unchanged.\n\n")
                && text.contains("| K | newly planned | none |  |"),
            "{text}"
        );
        assert!(text.contains("| F | no longer planned |  |  |"), "{text}");
        assert!(
            line("| H |").starts_with("| H | query text changed (requests: changed) | none | `"),
            "{text}"
        );
        assert!(
            line("| J |").starts_with("| J | query text changed (requests: gained statements) | `")
                && line("| J |").contains("w.tooltip.json` | `"),
            "{text}"
        );
        assert!(
            text.contains("Worksheets whose fused texts changed: changed 2.\n")
                && text.contains(
                    "Worksheets whose request texts changed: gained statements 1, changed 1.\n"
                ),
            "{text}"
        );
        assert!(
            !text.contains("| A |"),
            "unchanged worksheets are counted, not listed"
        );
    }

    #[test]
    fn a_directory_that_is_not_a_census_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let error = compare(dir.path(), dir.path(), &[], &[], &BTreeMap::new())
            .unwrap_err()
            .to_string();
        assert!(error.contains("not a census directory"), "{error}");
    }

    /// Writes a census list giving each `(id, repo)`.
    fn list(dir: &Path, entries: &[(&str, &str)]) {
        let entries: Vec<_> = entries
            .iter()
            .map(|(id, repo)| json!({"id": id, "repo": repo, "status": "fetched"}))
            .collect();
        std::fs::write(
            dir.join("list.json"),
            json!({"method": "test", "entries": entries}).to_string(),
        )
        .unwrap();
    }

    /// Sets a capture's view URL.
    fn view_url(path: &Path, url: &str) {
        let mut value: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        value["source"]["viewUrl"] = json!(url);
        std::fs::write(path, value.to_string()).unwrap();
    }

    #[test]
    fn a_capture_belongs_to_the_workbook_its_view_url_names_whatever_its_file_is_called() {
        let (base, new, caps) = (
            tempfile::tempdir().unwrap(),
            tempfile::tempdir().unwrap(),
            tempfile::tempdir().unwrap(),
        );
        // Three workbooks change. `long-census-id` and `other` are listed with their Tableau
        // Public names; `folder` (a workbook found in a folder) is not.
        for dir in [base.path(), new.path()] {
            list(
                dir,
                &[("long-census-id", "LongRepo"), ("other", "OtherRepo")],
            );
        }
        for (id, sheet) in [("long-census-id", "A"), ("other", "B"), ("folder", "C")] {
            workbook(base.path(), id, &[(sheet, true, "x", "")], &[], &[]);
            workbook(new.path(), id, &[(sheet, true, "y", "")], &[], &[]);
        }
        // A capture under a shorter id, of `long-census-id`'s view; one named after `other` but
        // of `long-census-id`'s view (a retake filed under the wrong name), which `other` must
        // not take; one under a fleet id that the id map gives as `folder`.
        let short = caps.path().join("wave").join("long_cens.json");
        capture(&short, &["A"], &[]);
        view_url(
            &short,
            "https://public.tableau.com/views/LongRepo/Main?:embed=y",
        );
        let misfiled = caps.path().join("other.json");
        capture(&misfiled, &["A", "B"], &[]);
        view_url(
            &misfiled,
            "https://public.tableau.com/app/profile/someone/viz/LongRepo/Main",
        );
        let fleet = caps.path().join("fold.json");
        capture(&fleet, &["C"], &[]);
        view_url(&fleet, "https://public.tableau.com/views/FolderRepo/Main");
        std::fs::write(
            caps.path().join("map.json"),
            json!([{"workbook": "fold", "workbookId": "folder", "worksheet": "C"}]).to_string(),
        )
        .unwrap();
        let id_map = super::read_id_map(&caps.path().join("map.json")).unwrap();

        let c = compare(
            base.path(),
            new.path(),
            &[caps.path().to_path_buf()],
            &[],
            &id_map,
        )
        .unwrap();
        let row = |wb: &str| c.rows.iter().find(|r| r.workbook == wb).unwrap();
        assert_eq!(
            row("long-census-id").captures,
            Some(vec![misfiled.clone(), short.clone()])
        );
        assert_eq!(row("long-census-id").held, Some(true));
        assert_eq!(row("other").captures, Some(Vec::new()), "not by its name");
        assert_eq!(row("other").held, Some(false));
        assert_eq!(row("folder").captures, Some(vec![fleet.clone()]));
        assert_eq!(row("folder").held, Some(true));
        assert_eq!(c.matched_by_name, ["folder"]);
        let text = markdown(&c);
        assert!(
            text.contains(
                "records no Tableau Public name (`repo`) for 1 of the workbooks to judge (folder)"
            ) && text.ends_with(
                "changed 3 in 3 workbooks: 2 with a capture that holds the worksheet, 1 without\n"
            ),
            "{text}"
        );
    }

    /// Two workbooks listed with their Tableau Public names, each with one worksheet whose text
    /// changes.
    fn two_changed(base: &Path, new: &Path) {
        for dir in [base, new] {
            list(
                dir,
                &[("long-census-id", "LongRepo"), ("other", "OtherRepo")],
            );
        }
        for (id, sheet) in [("long-census-id", "A"), ("other", "B")] {
            workbook(base, id, &[(sheet, true, "x", "")], &[], &[]);
            workbook(new, id, &[(sheet, true, "y", "")], &[], &[]);
        }
    }

    #[test]
    fn files_whose_name_or_directory_says_they_are_not_captures_are_not_opened() {
        let (base, new, caps) = (
            tempfile::tempdir().unwrap(),
            tempfile::tempdir().unwrap(),
            tempfile::tempdir().unwrap(),
        );
        two_changed(base.path(), new.path());
        // Captures of the same view, all whole: one written by a capture command to its
        // standard output, one inside a run directory, one under a name the tool writes for a
        // plan, one beside an app's packages.
        let url = "https://public.tableau.com/views/LongRepo/Main";
        let stdout = caps.path().join("wave").join("batch.stdout.json");
        let in_run = caps
            .path()
            .join("run")
            .join("workbooks")
            .join("a")
            .join("c.json");
        let plan = caps.path().join("wave").join("plan.json");
        let packaged = caps.path().join("node_modules").join("c.json");
        for path in [&stdout, &in_run, &plan, &packaged] {
            capture(path, &["A"], &[]);
            view_url(path, url);
        }
        std::fs::write(in_run.with_file_name("scorecard.json"), "{}").unwrap();

        let c = compare(
            base.path(),
            new.path(),
            &[caps.path().to_path_buf()],
            &[],
            &BTreeMap::new(),
        )
        .unwrap();
        let row = c
            .rows
            .iter()
            .find(|r| r.workbook == "long-census-id")
            .unwrap();
        assert_eq!(row.captures, Some(vec![stdout]));
        for name in [
            "w.evidence.json",
            "w.stamp.json",
            "w-scenarios.json",
            "package.json",
            "tsconfig.app.json",
            "diagnostics.json",
        ] {
            assert!(super::never_a_capture(name), "{name}");
        }
        for name in ["w.json", "w.stdout.json", "w.pre-ln.json", "capture.json"] {
            assert!(!super::never_a_capture(name), "{name}");
        }
    }

    #[test]
    fn a_capture_index_gives_each_capture_s_view_without_opening_files_it_does_not_list() {
        let (base, new, tree) = (
            tempfile::tempdir().unwrap(),
            tempfile::tempdir().unwrap(),
            tempfile::tempdir().unwrap(),
        );
        two_changed(base.path(), new.path());
        let caps = tree.path().join("out").join("captures");
        // Listed in the index, with paths from the tree's root and written with `/`: a capture
        // of `long-census-id`, under a short id; one whose own view is `other`'s though the
        // index says `long-census-id`'s (an index out of date); a file that is not a capture; a
        // file that no longer exists.
        let short = caps.join("long_c.json");
        capture(&short, &["A"], &[]);
        view_url(&short, "https://public.tableau.com/views/LongRepo/Main");
        let retaken = caps.join("retaken.json");
        capture(&retaken, &["A", "B"], &[]);
        view_url(&retaken, "https://public.tableau.com/views/OtherRepo/Main");
        std::fs::write(caps.join("batch.stdout.json"), "{\"lines\": []}").unwrap();
        // Not listed: a capture of `other`, found only by searching the directory.
        let unlisted = caps.join("other_c.json");
        capture(&unlisted, &["B"], &[]);
        view_url(&unlisted, "https://public.tableau.com/views/OtherRepo/Main");
        let long = "https://public.tableau.com/views/LongRepo/Main";
        let index = tree
            .path()
            .join("out")
            .join("waves")
            .join("capture-index.json");
        std::fs::create_dir_all(index.parent().unwrap()).unwrap();
        std::fs::write(
            &index,
            json!({"about": "test", "captures": [
                {"censusId": "long-census-id", "capture": "out/captures/long_c.json",
                 "viewUrl": long, "capturedAt": null},
                {"capture": "out/captures/retaken.json", "viewUrl": long},
                {"capture": "out/captures/batch.stdout.json", "viewUrl": long},
                {"capture": "out/captures/gone.json", "viewUrl": long},
            ]})
            .to_string(),
        )
        .unwrap();
        let listed = super::read_capture_index(&index).unwrap();
        assert_eq!(listed.len(), 3, "the missing file is left out: {listed:?}");
        assert_eq!(
            listed[0].0, short,
            "resolved from an ancestor, with this platform's separator"
        );

        let row = |c: &super::Changed, wb: &str| {
            let row = c.rows.iter().find(|r| r.workbook == wb).unwrap();
            (row.captures.clone().unwrap(), row.held.unwrap())
        };
        // The index alone: nothing else is opened, so `other`'s unlisted capture is not found.
        let alone = compare(base.path(), new.path(), &[], &listed, &BTreeMap::new()).unwrap();
        assert_eq!(row(&alone, "long-census-id"), (vec![short.clone()], true));
        assert_eq!(row(&alone, "other"), (Vec::new(), false));
        // With the directory: the files the index lists are taken once, the others found by
        // what they record.
        let both = compare(
            base.path(),
            new.path(),
            std::slice::from_ref(&caps),
            &listed,
            &BTreeMap::new(),
        )
        .unwrap();
        assert_eq!(row(&both, "long-census-id"), (vec![short], true));
        assert_eq!(row(&both, "other"), (vec![unlisted], true));
        assert_eq!((both.with_capture, both.without_capture), (2, 0));

        std::fs::write(
            &index,
            json!({"captures": [{"capture": "a.json"}]}).to_string(),
        )
        .unwrap();
        let error = super::read_capture_index(&index).unwrap_err().to_string();
        assert!(
            error.contains("no `capture` path or no `viewUrl`"),
            "{error}"
        );
    }

    /// Writes a plan with one model table whose column `column` copies `source_<literal>`, or
    /// with no table when `column` is empty.
    fn model_plan(dir: &Path, id: &str, column: &str, literal: i64) {
        let plan = dir.join("runs").join(id).join("plan").join(id);
        std::fs::create_dir_all(&plan).unwrap();
        let columns = json!([{
            "name": column, "finishing": false, "deltaName": "a", "valueType": "string",
            "definition": {"kind": "copy", "column": format!("source_{literal}")},
            "represents": []
        }]);
        let designs = if column.is_empty() {
            json!([])
        } else {
            json!([{"datasource": "federated.x", "tables": [{
                "name": "Orders", "sourceTable": "orders", "deltaTable": "orders_model",
                "columns": columns
            }]}])
        };
        let value = json!({"workbook": "wb:W", "designs": designs, "worksheets": []});
        std::fs::write(plan.join("plan.json"), value.to_string()).unwrap();
    }

    #[test]
    fn models_are_compared_by_their_content_ids_in_the_workbooks_asked_for() {
        let (base, new) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        for (id, before, after) in [
            ("same", ("A", 1), ("A", 1)),
            ("definition", ("A", 1), ("Renamed", 1)),
            ("tables", ("A", 1), ("A", 2)),
            ("gone", ("A", 1), ("", 0)),
            ("not-asked", ("A", 1), ("A", 2)),
        ] {
            model_plan(base.path(), id, before.0, before.1);
            model_plan(new.path(), id, after.0, after.1);
        }
        let scope = super::Scope {
            workbooks: Some(
                ["same", "definition", "tables", "gone", "absent"]
                    .map(str::to_owned)
                    .into(),
            ),
            models: true,
        };
        let c =
            super::compare_in(base.path(), new.path(), &[], &[], &BTreeMap::new(), &scope).unwrap();
        let models = c.models.as_ref().unwrap();
        let status: BTreeMap<&str, ModelStatus> = models
            .rows
            .iter()
            .map(|r| (r.workbook.as_str(), r.status))
            .collect();
        assert_eq!(
            status,
            BTreeMap::from([
                ("definition", ModelStatus::DefinitionOnly),
                ("gone", ModelStatus::NoModel),
                ("same", ModelStatus::Unchanged),
                ("tables", ModelStatus::TablesChanged),
            ])
        );
        let gone = models.rows.iter().find(|r| r.workbook == "gone").unwrap();
        assert!(gone.base.is_some() && gone.new.is_none(), "{gone:?}");
        assert!(gone.reasons[0].starts_with("new: "), "{:?}", gone.reasons);
        assert!((models.unchanged_share - 1.0 / 3.0).abs() < 1e-9);
        assert!(c.rows.iter().all(|r| r.workbook != "not-asked"));
        assert!(markdown(&c).contains("1 unchanged, 1 definition only, 1 tables changed, 1 with"));
    }
}
