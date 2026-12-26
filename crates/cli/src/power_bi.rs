//! Offline Power BI commands and the opt-in, Windows-only comparison of two pinned projects.

use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicU64, Ordering};

use anyhow::{Context, anyhow};
use rfm_fabric::attestation::Target;
use rfm_ir::coverage::Counts;
use rfm_powerbi::inventory::{
    Coverage, DiagnosticCounts, IgnoreCounts, Inventory, InventoryCounts,
};
use rfm_powerbi::{Entry, codes, produce};
use serde::Serialize;

mod bounded;
mod bracket;
mod report {
    include!("power_bi/report.rs");

    pub(super) const OFFLINE_RULES: &[(&str, &[u8])] = RULES;

    pub(super) mod readiness;
}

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
    #[command(about = "Write app input for the pages the producer supports. \
                 No query is run and nothing is compared with Power BI.")]
    AppInput(AppInputArgs),
    #[command(
        about = "Write a Power BI report scorecard.",
        long_about = "Write a Power BI report scorecard. Without `--workspace`, `--report` and \
                      `--model` this runs offline. On Windows only, those three together compare \
                      one of two pinned projects, named in the Power BI guide, with its published copy, \
                      using read-only requests. Any other project is refused. Each value is a GUID. \
                      Without a usable capture nothing can match. A finished card without a failure \
                      exits 5. A failure or an input error exits 1. Invalid usage exits 2. \
                      No result is a full pass."
    )]
    Run(RunArgs),
}

#[derive(Debug, clap::Args)]
struct RunArgs {
    #[command(flatten)]
    offline: report::Args,
    /// Published workspace GUID (Windows only).
    #[arg(long, requires_all = ["report", "model"])]
    workspace: Option<String>,
    /// Published report GUID (Windows only).
    #[arg(long, requires_all = ["workspace", "model"])]
    report: Option<String>,
    /// Published semantic model GUID (Windows only).
    #[arg(long, requires_all = ["workspace", "report"])]
    model: Option<String>,
}

fn target_from_args(
    args: &RunArgs,
) -> Option<Result<Target, rfm_fabric::attestation::RevisionMismatch>> {
    Some(Target::parse(
        args.workspace.as_deref()?,
        args.report.as_deref()?,
        args.model.as_deref()?,
    ))
}

fn run_report(args: &RunArgs) -> anyhow::Result<ExitCode> {
    let Some(target) = target_from_args(args) else {
        return report::run(&args.offline);
    };
    let Ok(target) = target else {
        eprintln!("error: --workspace, --report and --model must each be a GUID");
        return Ok(ExitCode::from(2));
    };
    anyhow::ensure!(cfg!(windows), "live comparison needs Windows");
    report::readiness::run_live(&args.offline, &target)
}

#[derive(Debug, clap::Args)]
struct InventoryArgs {
    /// Project folder with one .pbip shortcut, an explicit .pbip, or a definition.pbir.
    path: PathBuf,
    /// Print shareable counts and diagnostic codes, without names, paths or report text.
    #[arg(long)]
    summary: bool,
}

#[derive(Debug, clap::Args)]
struct AppInputArgs {
    /// Project folder with one .pbip shortcut, an explicit .pbip, or a definition.pbir.
    path: PathBuf,
    /// New file for the app input. As sensitive as the report, including with --summary.
    #[arg(long)]
    out: PathBuf,
    /// Print shareable counts and codes, without names, paths or query text.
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
pub fn run(args: &Args) -> anyhow::Result<ExitCode> {
    match &args.command {
        Command::Inventory(args) => {
            let inventory = with_entry(&args.path, rfm_powerbi::open_inventory)?;
            if args.summary {
                crate::print_json(&Summary::from(&inventory))
            } else {
                crate::print_json(&inventory)
            }
        }
        Command::AppInput(args) => {
            let output = with_entry(&args.path, produce::open)?;
            write_app_input(&args.out, &output.app_input)
                .context("Cannot write app input. Use a new, writable output file.")?;
            eprintln!("{}", output.record.outcome().message());
            if args.summary {
                crate::print_json(&output.record.summary())
            } else {
                crate::print_json(&output.record)
            }
        }
        Command::Run(args) => return run_report(args),
    }?;
    Ok(ExitCode::SUCCESS)
}

fn write_app_input(path: &Path, app: &impl Serialize) -> anyhow::Result<()> {
    drop(File::create_new(path)?);
    let reservation = PendingFile::new(path.to_owned());
    let (temporary, file) = PendingFile::beside(path)?;
    {
        let mut writer = BufWriter::new(file);
        serde_json::to_writer_pretty(&mut writer, app)?;
        writer.write_all(b"\n")?;
        writer.flush()?;
    }
    fs::rename(&temporary.path, path)?;
    temporary.keep();
    reservation.keep();
    Ok(())
}

struct PendingFile {
    path: PathBuf,
    remove_on_drop: bool,
}

impl PendingFile {
    const fn new(path: PathBuf) -> Self {
        Self {
            path,
            remove_on_drop: true,
        }
    }

    fn beside(path: &Path) -> std::io::Result<(Self, File)> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        loop {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let temp =
                path.with_file_name(format!(".power-bi-{}-{id}.partial", std::process::id()));
            if temp == path {
                continue;
            }
            match File::create_new(&temp) {
                Ok(file) => return Ok((Self::new(temp), file)),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
        }
    }

    fn keep(mut self) {
        self.remove_on_drop = false;
    }
}

impl Drop for PendingFile {
    fn drop(&mut self) {
        if self.remove_on_drop {
            let _ = fs::remove_file(&self.path);
        }
    }
}

fn with_entry<T>(
    path: &Path,
    read: impl FnOnce(&Path, Entry<'_>) -> Result<T, rfm_powerbi::Error>,
) -> anyhow::Result<T> {
    at_entry(path, read)?.map_err(project_error)
}

fn at_entry<T>(path: &Path, read: impl FnOnce(&Path, Entry<'_>) -> T) -> anyhow::Result<T> {
    Ok(match path.extension().and_then(OsStr::to_str) {
        Some(extension @ ("pbip" | "pbir")) if !path.is_dir() => {
            // Resolve the current directory for bare filenames without following links.
            let path = std::path::absolute(path)
                .map_err(|_| anyhow!("{}: Cannot resolve the input path.", codes::UNSAFE_PATH))?;
            let parent = path.parent().ok_or_else(unsupported_layout)?;
            let name = portable_name(&path)?;
            if extension == "pbip" {
                read(parent, Entry::Shortcut(name))
            } else {
                let root = parent.parent().ok_or_else(unsupported_layout)?;
                let entry = format!("{}/{name}", portable_name(parent)?);
                read(root, Entry::Report(&entry))
            }
        }
        _ => read(path, Entry::Project),
    })
}

fn project_error(error: rfm_powerbi::Error) -> anyhow::Error {
    let code = error.code();
    if let Some(limit) = error.limit() {
        anyhow!("{code}: {error} {:?} (maximum {}).", limit.bound, limit.max)
    } else {
        anyhow!("{code}: {error}")
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde::ser::{Error as _, SerializeSeq as _};

    #[test]
    fn target_keeps_each_guid_with_its_flag() {
        use clap::Parser;

        #[derive(Parser)]
        struct Cli {
            #[command(flatten)]
            args: Args,
        }

        let cli = Cli::try_parse_from([
            "rayfin-migrate",
            "run",
            "project",
            "--out",
            "cards",
            "--model",
            "cccccccc-cccc-cccc-cccc-cccccccccccc",
            "--workspace",
            "AAAAAAAA-AAAA-AAAA-AAAA-AAAAAAAAAAAA",
            "--report",
            "bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb",
        ])
        .unwrap();
        let Command::Run(args) = cli.args.command else {
            panic!("comparison command");
        };
        assert_eq!(
            target_from_args(&args).unwrap().unwrap().ids(),
            [
                "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa",
                "bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb",
                "cccccccc-cccc-cccc-cccc-cccccccccccc",
            ],
            "workspace, report and model stay in that order",
        );
    }

    #[test]
    fn app_input_write_error_removes_the_reservation_and_temporary_file() {
        struct Interrupted<'a>(&'a Path);

        impl Serialize for Interrupted<'_> {
            fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                assert_eq!(
                    fs::metadata(self.0).map(|file| file.len()).ok(),
                    Some(0),
                    "reserve the destination before serializing"
                );
                let mut sequence = serializer.serialize_seq(None)?;
                sequence.serialize_element("partial app input")?;
                Err(S::Error::custom("interrupted app serialization"))
            }
        }

        let scratch = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
        let path = scratch.path().join("app-input.json");
        let err = write_app_input(&path, &Interrupted(&path)).unwrap_err();
        assert_eq!(err.to_string(), "interrupted app serialization");
        assert_eq!(fs::read_dir(scratch.path()).unwrap().count(), 0);
    }
}
