//! `rayfin-migrate repair`: the hand-off to a finishing agent (`docs/repair-and-learning.md`,
//! "The bounded repair agent").
//!
//! - `repair list` prints every residual item of a run's output directory or an assembled app,
//!   grouped by cause, with the files it concerns and the gates that re-check it
//!   (`rfm_run::repair`).
//! - `repair brief` prints one item's bounded brief, in Markdown, for an agent to work from.
//! - `repair check` judges one item again after the app was edited.

use std::cell::OnceCell;
use std::io::Write as _;
use std::path::PathBuf;
use std::process::ExitCode;

use rfm_fabric::Redactor;
use rfm_fabric::dax::{DaxQuery, DaxResult, DaxTransport as _, ExecuteQueriesTransport};
use rfm_run::repair;

use crate::print_json;

/// Arguments of `repair`.
#[derive(Debug, clap::Args)]
pub struct Args {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, clap::Subcommand)]
enum Command {
    /// Print every residual item of a run or an assembled app, grouped by cause.
    List(ListArgs),
    /// Print one item's brief (Markdown): what differs, the files, the rule, the check.
    Brief(BriefArgs),
    /// Judge one item again after the app was edited: exits 0 when the item passes and nothing
    /// that passed before fails, 1 when it does not, 5 when it has not finished (the item, or a
    /// gate it needs, could not be judged here): not a failed repair.
    ///
    /// Generates the app afresh to tell the edits apart, refuses edits the brief does not allow,
    /// runs G6, G2 and the fixture gates on the pages the edits reach, and runs a worksheet's
    /// query on the semantic model for G1. Prints a JSON report, also written to
    /// `repair/<item>/check.json` under the run's directory.
    Check(CheckArgs),
}

/// Arguments of `repair list`.
#[derive(Debug, clap::Args)]
struct ListArgs {
    /// A run's output directory (with `scorecard.json`), an assembled app's directory
    /// (`apps/<package>`), or an `assemble --out` directory holding one app.
    dir: PathBuf,
}

/// Arguments of `repair brief`.
#[derive(Debug, clap::Args)]
struct BriefArgs {
    /// As for `repair list`.
    dir: PathBuf,
    /// The item's id, as `repair list` gives it.
    #[arg(long)]
    item: String,
    /// Replace the workbook's values (members in Tableau's rows, in the gates' readings and in
    /// the formulas', filters' and parameters' literals) by placeholders.
    #[arg(long)]
    redact: bool,
    /// The workbook the run read (`.twbx` or `.twb`; checked by its SHA-256 when the run
    /// names one): a query item's brief then shows the worksheet's definition.
    #[arg(long, value_name = "FILE")]
    workbook: Option<PathBuf>,
    /// The oracle capture the run read (checked by its SHA-256), named in the brief's check
    /// command.
    #[arg(long, value_name = "FILE")]
    capture: Option<PathBuf>,
    /// Tableau's rendered view the run read (checked by its SHA-256), named in the brief's check
    /// command when it is not beside the capture.
    #[arg(long, value_name = "FILE")]
    evidence: Option<PathBuf>,
}

/// Arguments of `repair check`.
#[derive(Debug, clap::Args)]
struct CheckArgs {
    /// As for `repair list`.
    dir: PathBuf,
    /// The item's id, as `repair list` gives it.
    #[arg(long)]
    item: String,
    /// The oracle capture the run read (checked by its SHA-256); needed when the run read one.
    #[arg(long, value_name = "FILE")]
    capture: Option<PathBuf>,
    /// Tableau's rendered view the run read, when it is not beside the capture
    /// (`<capture>.evidence.json`).
    #[arg(long, value_name = "FILE")]
    evidence: Option<PathBuf>,
    /// The semantic model G1 runs the queries on, by name or id; defaults to the model the run
    /// deployed.
    #[arg(long)]
    model: Option<String>,
    /// The model's workspace id; defaults to RFM_FABRIC_WORKSPACE_ID.
    #[arg(long)]
    workspace: Option<String>,
}

/// Runs `repair`.
pub fn run(args: &Args) -> anyhow::Result<ExitCode> {
    match &args.command {
        Command::List(a) => print_json(&repair::list(&a.dir)?).map(|()| ExitCode::SUCCESS),
        Command::Brief(a) => {
            let text = repair::brief(
                &a.dir,
                &a.item,
                a.redact,
                a.workbook.as_deref(),
                a.capture.as_deref(),
                a.evidence.as_deref(),
            )?;
            std::io::stdout().lock().write_all(text.as_bytes())?;
            Ok(ExitCode::SUCCESS)
        }
        Command::Check(a) => check(a),
    }
}

fn check(a: &CheckArgs) -> anyhow::Result<ExitCode> {
    let model = match &a.model {
        Some(name) => Some(name.clone()),
        None => repair::locate(&a.dir)?.model,
    };
    let connection: OnceCell<Result<(ExecuteQueriesTransport, Redactor), String>> = OnceCell::new();
    let query = |q: &DaxQuery| -> Result<DaxResult, repair::ModelFailure> {
        let Some(name) = model.as_deref() else {
            return Err(repair::ModelFailure::Unavailable(
                "the run deployed none: give --model".into(),
            ));
        };
        let connected = connection.get_or_init(|| {
            crate::fabric::model_transport(a.workspace.as_deref(), name)
                .map_err(|e| format!("cannot reach the semantic model `{name}`: {e:#}"))
        });
        let (transport, redactor) = connected
            .as_ref()
            .map_err(|e| repair::ModelFailure::Unavailable(e.clone()))?;
        transport
            .execute(q)
            .map_err(|e| repair::ModelFailure::Failed(e.redacted(redactor).to_string()))
    };
    let packages = crate::run::packages_dir();
    let result = repair::check(
        &repair::CheckOptions {
            dir: &a.dir,
            item: &a.item,
            packages: &packages,
            capture: a.capture.as_deref(),
            evidence: a.evidence.as_deref(),
            model: Some(&query),
        },
        &mut |line| eprintln!("{line}"),
    )?;
    eprintln!("{}", result.summary);
    print_json(&result)?;
    Ok(match result.outcome {
        repair::CheckOutcome::Pass => ExitCode::SUCCESS,
        repair::CheckOutcome::Fail => ExitCode::FAILURE,
        repair::CheckOutcome::NotEvaluable => ExitCode::from(crate::run::NOT_FULLY_EVALUATED_EXIT),
    })
}
