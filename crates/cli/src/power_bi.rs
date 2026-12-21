//! `rayfin-migrate power-bi`: offline inventory of enhanced PBIR reports.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use anyhow::anyhow;
use rfm_ir::coverage::Counts;
use rfm_powerbi::inventory::{
    Coverage, DiagnosticCounts, IgnoreCounts, Inventory, InventoryCounts,
};
use rfm_powerbi::{Entry, codes};
use serde::Serialize;

/// Arguments of `power-bi`.
#[derive(Debug, clap::Args)]
pub struct Args {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, clap::Subcommand)]
enum Command {
    /// Print the objects, coverage and diagnostics of an enhanced PBIR report as JSON.
    ///
    /// The shape of this output is not yet a contract: it can change between merges while this
    /// source is in progress.
    ///
    /// The complete output is as sensitive as the report. Use --summary for counts and codes
    /// that are safe to share.
    Inventory(InventoryArgs),
}

#[derive(Debug, clap::Args)]
struct InventoryArgs {
    /// Project folder with one .pbip shortcut, an explicit .pbip, or a definition.pbir.
    path: PathBuf,
    /// Print shareable counts and diagnostic codes, without names, paths or report text.
    #[arg(long)]
    summary: bool,
}

#[derive(Serialize)]
struct Summary<'a> {
    counts: &'a InventoryCounts,
    coverage: CoverageTotals<'a>,
    diagnostics: DiagnosticSummary<'a>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CoverageTotals<'a> {
    parts: &'a Counts,
    json: &'a Counts,
    #[serde(skip_serializing_if = "Option::is_none")]
    tmdl: Option<&'a Counts>,
    unscanned: u64,
    ignored_by_rule: &'a IgnoreCounts,
    suppressed_diagnostics: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct DiagnosticSummary<'a> {
    by_code: &'a DiagnosticCounts,
}

impl<'a> From<&'a Inventory> for Summary<'a> {
    fn from(inventory: &'a Inventory) -> Self {
        let Coverage {
            parts,
            json,
            tmdl,
            unscanned,
            complete: _,
            ignored_by_rule,
            suppressed_diagnostics,
        } = &inventory.coverage;
        Self {
            counts: &inventory.counts,
            coverage: CoverageTotals {
                parts,
                json,
                tmdl: (tmdl.total != 0).then_some(tmdl),
                unscanned: *unscanned,
                ignored_by_rule,
                suppressed_diagnostics: *suppressed_diagnostics,
            },
            diagnostics: DiagnosticSummary {
                by_code: &inventory.diagnostic_counts,
            },
        }
    }
}

/// Runs a `power-bi` command and prints its JSON.
pub fn run(args: &Args) -> anyhow::Result<()> {
    match &args.command {
        Command::Inventory(args) => {
            let inventory = read(&args.path)?;
            if args.summary {
                crate::print_json(&Summary::from(&inventory))
            } else {
                crate::print_json(&inventory)
            }
        }
    }
}

fn read(path: &Path) -> anyhow::Result<Inventory> {
    let result = match path.extension().and_then(OsStr::to_str) {
        Some(extension @ ("pbip" | "pbir")) if !path.is_dir() => {
            // Resolve the current directory for bare filenames without following links.
            let path = std::path::absolute(path)
                .map_err(|_| anyhow!("{}: Cannot resolve the input path.", codes::UNSAFE_PATH))?;
            let parent = path.parent().ok_or_else(unsupported_layout)?;
            let name = portable_name(&path)?;
            if extension == "pbip" {
                rfm_powerbi::open_inventory(parent, Entry::Shortcut(name))
            } else {
                let root = parent.parent().ok_or_else(unsupported_layout)?;
                let entry = format!("{}/{name}", portable_name(parent)?);
                rfm_powerbi::open_inventory(root, Entry::Report(&entry))
            }
        }
        _ => rfm_powerbi::open_inventory(path, Entry::Project),
    };
    result.map_err(|error| {
        let code = error.code();
        if let Some(limit) = error.limit() {
            anyhow!("{code}: {error} {:?} (maximum {}).", limit.bound, limit.max)
        } else {
            anyhow!("{code}: {error}")
        }
    })
}

fn unsupported_layout() -> anyhow::Error {
    anyhow!(
        "{}: Supply a project folder, a .pbip shortcut or a definition.pbir file.",
        codes::UNSUPPORTED_LAYOUT
    )
}

fn portable_name(path: &Path) -> anyhow::Result<&str> {
    path.file_name()
        .and_then(OsStr::to_str)
        .ok_or_else(|| anyhow!("{}: The entry name is not portable.", codes::UNSAFE_PATH))
}
