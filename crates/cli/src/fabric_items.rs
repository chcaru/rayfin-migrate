//! `rayfin-migrate fabric items` and `fabric clean`: what the tool has put in a workspace, and
//! removing it.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context as _, bail};
use rfm_fabric::inventory::{self, Budget, Decision, Inventory, OwnedItem, Role};
use rfm_fabric::stage::{self, RUN_LAKEHOUSE, scope_prefix};
use rfm_fabric::{FabricClient, HttpClient, PowerBiClient};
use rfm_run::batch::Job;
use serde::Serialize;

use crate::fabric::{resolve_workspace, token_provider, workspace_redactor};

/// What still names an item: manifests and run directories.
#[derive(Debug, Default, clap::Args)]
pub(crate) struct Naming {
    /// A batch manifest whose workbooks' staging notebooks, statistics notebooks, derive
    /// notebooks and models count as named (kept by a clean). Repeatable. It names a job's
    /// notebook whether or not one exists, so it also keeps those older binaries left behind:
    /// to clean them, keep the batch's items with `--runs` instead.
    #[arg(long = "manifest", value_name = "TOML")]
    manifests: Vec<PathBuf>,
    /// A run or batch output directory: every item its scorecards and deploy reports name
    /// counts as named (kept by a clean): its models and apps, and only the notebooks a run
    /// recorded. Repeatable.
    #[arg(long = "runs", value_name = "DIR")]
    runs: Vec<PathBuf>,
}

#[derive(Debug, clap::Args)]
pub(crate) struct ItemsArgs {
    /// Only the tool's items whose name, staging id, model id or app starts with this.
    #[arg(long)]
    prefix: Option<String>,
    #[command(flatten)]
    naming: Naming,
    /// The workspace id. Defaults to RFM_FABRIC_WORKSPACE_ID, then to `workspaceId` in
    /// ~/.rayfin-migrate/dev-environment.json.
    #[arg(long)]
    workspace: Option<String>,
}

#[derive(Debug, clap::Args)]
pub(crate) struct CleanArgs {
    /// Delete only the tool's items whose name, staging id, model id or app starts with this.
    #[arg(long)]
    prefix: String,
    /// Delete only items last made or used longer ago than this: `<n>d`, `<n>h`, `<n>m` or
    /// `<n>s`. An item whose age the service does not give is kept.
    #[arg(long, value_parser = parse_age)]
    older_than: Option<Duration>,
    /// Print what would be deleted and why the rest is kept; delete nothing.
    #[arg(long)]
    dry_run: bool,
    #[command(flatten)]
    naming: Naming,
    /// The workspace id. Defaults to RFM_FABRIC_WORKSPACE_ID, then to `workspaceId` in
    /// ~/.rayfin-migrate/dev-environment.json.
    #[arg(long)]
    workspace: Option<String>,
}

fn parse_age(text: &str) -> Result<Duration, String> {
    let split = text
        .find(|c: char| !c.is_ascii_digit())
        .ok_or_else(|| format!("`{text}` has no unit: use d, h, m or s"))?;
    let (number, unit) = text.split_at(split);
    let n: u64 = number
        .parse()
        .map_err(|_| format!("`{text}` does not start with a number"))?;
    let seconds = match unit {
        "d" => 86_400,
        "h" => 3_600,
        "m" => 60,
        "s" => 1,
        _ => return Err(format!("unknown unit `{unit}`: use d, h, m or s")),
    };
    Ok(Duration::from_secs(n.saturating_mul(seconds)))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ItemsOutput<'a> {
    /// Every item that holds a slot, of any kind: live and recoverable.
    total: usize,
    /// The most items a workspace holds.
    limit: usize,
    /// Live items, of any kind.
    live: usize,
    /// Recoverable items (deleted softly, still counted until their retention ends), of any kind.
    recoverable: usize,
    /// Every live item in the workspace by type.
    by_type: &'a BTreeMap<String, usize>,
    /// Every recoverable item in the workspace by type.
    recoverable_by_type: &'a BTreeMap<String, usize>,
    /// The tool's items listed below, by role.
    by_role: BTreeMap<Role, usize>,
    /// How many of them a given manifest or run still names.
    named: usize,
    items: &'a [OwnedItem],
}

pub(crate) fn run_items(args: &ItemsArgs) -> anyhow::Result<()> {
    let inventory = load(
        args.workspace.as_deref(),
        args.prefix.as_deref(),
        &args.naming,
    )?;
    crate::print_json(&ItemsOutput {
        total: inventory.total,
        limit: inventory.limit,
        live: inventory.live,
        recoverable: inventory.recoverable,
        by_type: &inventory.by_type,
        recoverable_by_type: &inventory.recoverable_by_type,
        by_role: inventory.by_role(),
        named: inventory
            .items
            .iter()
            .filter(|i| !i.named_by.is_empty())
            .count(),
        items: &inventory.items,
    })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CleanOutput {
    dry_run: bool,
    /// Items holding a slot before the clean, live and recoverable.
    total: usize,
    limit: usize,
    /// Of which recoverable.
    recoverable: usize,
    /// Items deleted (or, on a dry run, that would be).
    deleted: usize,
    kept: usize,
    /// Deletions that failed.
    failed: usize,
    items: Vec<CleanItem>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CleanItem {
    #[serde(rename = "type")]
    item_type: String,
    name: String,
    /// For a recoverable item, when the service would delete it for good.
    #[serde(skip_serializing_if = "Option::is_none")]
    recoverable_until: Option<String>,
    #[serde(flatten)]
    decision: Decision,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

pub(crate) fn run_clean(args: &CleanArgs) -> anyhow::Result<()> {
    if args.prefix.trim().is_empty() {
        bail!("--prefix must not be empty: a clean never takes every item of the tool's at once");
    }
    let workspace_id = resolve_workspace(args.workspace.as_deref())?;
    let redactor = workspace_redactor(&workspace_id);
    let http = HttpClient::new(token_provider()?);
    let fabric = FabricClient::new(http.clone());
    let powerbi = PowerBiClient::new(http);
    let mut inventory = inventory::inventory(&fabric, &powerbi, &workspace_id, Some(&args.prefix))
        .map_err(|e| redactor.error(e))?;
    mark_named(&mut inventory, &args.naming)?;
    let plan = inventory::plan_clean(&inventory, args.older_than, jiff::Timestamp::now());
    let errors = if args.dry_run {
        BTreeMap::new()
    } else {
        inventory::clean(&fabric, &workspace_id, &plan, &mut |line| {
            eprintln!("{line}")
        })
    };
    let items: Vec<CleanItem> = plan
        .into_iter()
        .map(|(item, decision)| CleanItem {
            error: errors
                .get(&item.id)
                .cloned()
                .flatten()
                .map(|e| redactor.text(&e)),
            item_type: item.item_type,
            name: item.name,
            recoverable_until: item.recoverable_until,
            decision,
        })
        .collect();
    let failed = items.iter().filter(|i| i.error.is_some()).count();
    let deleting = items
        .iter()
        .filter(|i| i.decision == Decision::Delete)
        .count();
    crate::print_json(&CleanOutput {
        dry_run: args.dry_run,
        total: inventory.total,
        limit: inventory.limit,
        recoverable: inventory.recoverable,
        deleted: deleting - failed,
        kept: items.len() - deleting,
        failed,
        items,
    })?;
    if failed > 0 {
        bail!("{failed} of {deleting} deletions failed");
    }
    Ok(())
}

fn load(
    workspace: Option<&str>,
    prefix: Option<&str>,
    naming: &Naming,
) -> anyhow::Result<Inventory> {
    let workspace_id = resolve_workspace(workspace)?;
    let redactor = workspace_redactor(&workspace_id);
    let http = HttpClient::new(token_provider()?);
    let fabric = FabricClient::new(http.clone());
    let powerbi = PowerBiClient::new(http);
    let mut inventory = inventory::inventory(&fabric, &powerbi, &workspace_id, prefix)
        .map_err(|e| redactor.error(e))?;
    mark_named(&mut inventory, naming)?;
    Ok(inventory)
}

/// Fills each item's `named_by` from the manifests and run directories given.
fn mark_named(inventory: &mut Inventory, naming: &Naming) -> anyhow::Result<()> {
    let mut sources: Vec<(String, BTreeSet<String>)> = Vec::new();
    for manifest in &naming.manifests {
        sources.push((manifest.display().to_string(), manifest_names(manifest)?));
    }
    for dir in &naming.runs {
        sources.push((dir.display().to_string(), run_names(dir)?));
    }
    for item in &mut inventory.items {
        let typed = format!("{} {}", item.item_type, item.name);
        for (source, names) in &sources {
            if names.contains(&item.name) || names.contains(&typed) {
                item.named_by.push(source.clone());
            }
        }
    }
    Ok(())
}

/// The item names a manifest's workbooks use: their staging, statistics and derive notebooks
/// and their models, as a run of each would name them.
fn manifest_names(path: &Path) -> anyhow::Result<BTreeSet<String>> {
    let jobs = rfm_run::batch::load(path)
        .with_context(|| format!("cannot read the manifest {}", path.display()))?;
    Ok(jobs.iter().flat_map(job_names).collect())
}

/// A job's item names as its run makes them (in the lakehouse `run` uses when the manifest names
/// none): its model last.
fn job_names(job: &Job) -> Vec<String> {
    let staging = job
        .staging_id
        .clone()
        .unwrap_or_else(|| stage::default_staging_id(&job.workbook));
    let model = job.model_id.clone().unwrap_or_else(|| staging.clone());
    let lakehouse = job.lakehouse.as_deref().unwrap_or(RUN_LAKEHOUSE);
    let Some(scope) = scope_prefix(lakehouse) else {
        return Vec::new();
    };
    vec![
        format!("{scope}stage_{staging}"),
        format!("{scope}stats_{staging}"),
        format!("{scope}derive_{model}"),
        format!("{scope}model_{model}"),
    ]
}

/// Before a batch starts: refuses it when the workspace has no room for the models and apps it
/// would create (a workspace holds at most 1,000 items, and a model or app the batch cannot
/// create fails its workbook after its Spark work is spent).
pub(crate) fn check_room(
    workspace: Option<&str>,
    jobs: &[Job],
    out: &Path,
    deploy: bool,
) -> anyhow::Result<()> {
    let inventory = load(workspace, None, &Naming::default())?;
    let models: Vec<String> = jobs.iter().filter_map(|job| job_names(job).pop()).collect();
    let apps = if deploy {
        jobs.iter()
            .filter(|job| !deployed(&inventory, &rfm_run::batch::run_dir(out, &job.id)))
            .count()
    } else {
        0
    };
    // The batch's Spark jobs take one lane, so one job notebook at a time, deleted for good
    // when its job ends.
    let budget = Budget::of(&inventory, &models, apps, 1);
    eprintln!(
        "workspace: {} of {} items ({} of them recoverable: deleted softly, counted until their \
         retention ends); the batch adds up to {} models, {} app items and 1 job notebook at a time",
        budget.total, budget.limit, budget.recoverable, budget.new_models, budget.new_app_items
    );
    if !budget.fits() {
        bail!(
            "the workspace has no room for this batch: {} items now ({} of them recoverable), {} \
             at the batch's fullest, and a workspace holds {}. Remove what is no longer needed \
             (`fabric items`, then `fabric clean --prefix <p> --dry-run`; a clean deletes the \
             tool's recoverable items for good), use another workspace, or pass --no-room-check",
            budget.total,
            budget.recoverable,
            budget.peak(),
            budget.limit
        );
    }
    Ok(())
}

/// Whether a workbook's last run deployed an app that is in the workspace.
fn deployed(inventory: &Inventory, run: &Path) -> bool {
    let Some(names) = run.is_dir().then(|| run_names(run).ok()).flatten() else {
        return false;
    };
    inventory.items.iter().any(|item| {
        item.owner.role == Role::AppBackend
            && !item.is_recoverable()
            && (names.contains(&item.name)
                || names.contains(&format!("{} {}", item.item_type, item.name)))
    })
}

/// Every string in the scorecards and deploy reports under a run or batch directory: a run
/// names its items (models, notebooks, an app's backend and connector) there.
fn run_names(dir: &Path) -> anyhow::Result<BTreeSet<String>> {
    if !dir.is_dir() {
        bail!("{} is not a directory", dir.display());
    }
    let mut names = BTreeSet::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let entries =
            std::fs::read_dir(&dir).with_context(|| format!("cannot read {}", dir.display()))?;
        for entry in entries {
            let entry = entry?;
            let path = entry.path();
            let name = entry.file_name();
            if entry.file_type()?.is_dir() {
                // An app's dependencies and build output name nothing of the workspace.
                if !matches!(
                    name.to_str(),
                    Some("node_modules" | ".git" | "dist" | "target")
                ) {
                    stack.push(path);
                }
            } else if matches!(
                name.to_str(),
                Some("scorecard.json" | "deploy.json" | "report.json")
            ) {
                let text = std::fs::read_to_string(&path)
                    .with_context(|| format!("cannot read {}", path.display()))?;
                if let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) {
                    collect_strings(&value, &mut names);
                }
            }
        }
    }
    Ok(names)
}

fn collect_strings(value: &serde_json::Value, out: &mut BTreeSet<String>) {
    match value {
        serde_json::Value::String(s) => {
            out.insert(s.clone());
        }
        serde_json::Value::Array(items) => items.iter().for_each(|v| collect_strings(v, out)),
        serde_json::Value::Object(map) => map.values().for_each(|v| collect_strings(v, out)),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_age_has_a_unit() {
        assert_eq!(parse_age("7d"), Ok(Duration::from_secs(7 * 86_400)));
        assert_eq!(parse_age("12h"), Ok(Duration::from_secs(12 * 3_600)));
        assert_eq!(parse_age("30m"), Ok(Duration::from_secs(1_800)));
        assert!(parse_age("7").is_err());
        assert!(parse_age("7w").is_err());
        assert!(parse_age("d").is_err());
    }

    #[test]
    fn a_job_names_the_items_its_run_makes() {
        let dir = tempfile::tempdir().unwrap();
        let manifest = dir.path().join("m.toml");
        std::fs::write(dir.path().join("a.twbx"), b"").unwrap();
        std::fs::write(
            &manifest,
            "version = 1\n[defaults]\nstaging_prefix = \"p_\"\nmodel_prefix = \"m_\"\n\
             [[workbook]]\nid = \"a\"\nworkbook = \"a.twbx\"\nview_url = \"https://x/views/a/b\"\n",
        )
        .unwrap();
        let jobs = rfm_run::batch::load(&manifest).unwrap();
        assert_eq!(
            job_names(&jobs[0]),
            [
                "rfm_slice_stage_p_a",
                "rfm_slice_stats_p_a",
                "rfm_slice_derive_m_a",
                "rfm_slice_model_m_a"
            ]
        );
    }

    #[test]
    fn a_run_names_every_string_of_its_reports() {
        let dir = tempfile::tempdir().unwrap();
        let run = dir.path().join("runs").join("a");
        std::fs::create_dir_all(run.join("node_modules")).unwrap();
        std::fs::write(
            run.join("scorecard.json"),
            r#"{"items":{"left":["SemanticModel rfm_w_model_a"]}}"#,
        )
        .unwrap();
        std::fs::write(
            run.join("node_modules").join("scorecard.json"),
            r#"{"x":"rfm_w_model_b"}"#,
        )
        .unwrap();
        let names = run_names(dir.path()).unwrap();
        assert!(names.contains("SemanticModel rfm_w_model_a"));
        assert!(!names.contains("rfm_w_model_b"));
    }
}
