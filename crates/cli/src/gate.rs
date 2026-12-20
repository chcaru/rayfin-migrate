//! `rayfin-migrate gate`: run a validation gate on files.

use std::path::{Path, PathBuf};

use anyhow::{Context as _, bail};
use rfm_ir::gates::{CandidateTable, ColumnMapping, G1Report, GateOutcome};
use rfm_ir::oracle::{DEFAULT_SCENARIO_ID, EvidenceCapture, OracleCapture};
use rfm_validate::gates::g1::{self, Candidate, G1Options};
use serde::de::DeserializeOwned;

/// Arguments of `gate`.
#[derive(Debug, clap::Args)]
pub struct Args {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, clap::Subcommand)]
enum Command {
    /// Gate G1: compare a candidate table with the summary data Tableau computed for one
    /// worksheet in one scenario of an oracle capture.
    ///
    /// Prints the G1 report as JSON; exits with 1 unless the gate passes (a failure, or a
    /// worksheet that cannot be evaluated).
    G1(G1Args),
    /// The rules this program judges with: per gate whose verdict is carried forward (G1, the
    /// tooltips, the filter domains), a digest of the gate's own source files, made when the
    /// program was built, and their short print.
    ///
    /// Prints them as JSON. A census writes them beside each workbook's runs so that a truth
    /// row judged by another version of a gate is seen as stale (`fleet truth --stale`).
    Rules,
}

#[derive(Debug, clap::Args)]
struct G1Args {
    /// The oracle capture (JSON written by `oracle capture`).
    #[arg(long)]
    oracle: PathBuf,
    /// The scenario id.
    #[arg(long, default_value = DEFAULT_SCENARIO_ID)]
    scenario: String,
    /// The worksheet name.
    #[arg(long)]
    worksheet: String,
    /// The candidate table (JSON: `columns` with a `name` and an optional `type`, and `rows`).
    #[arg(long)]
    candidate: PathBuf,
    /// The column mapping (JSON: one rule per oracle column).
    #[arg(long = "map")]
    mapping: PathBuf,
    /// The maximum number of examples per diagnosis section.
    #[arg(long, default_value_t = G1Options::default().example_cap)]
    examples: usize,
    /// The view's evidence capture (JSON written by `oracle evidence`): its hovers decide the
    /// columns the summary data leaves Null on one marks layer (the layer-null rule). Without
    /// it, a value in such a column is not judged.
    #[arg(long)]
    evidence: Option<PathBuf>,
}

/// Runs a `gate` command, printing its JSON report.
///
/// # Errors
///
/// When an input cannot be read, or the gate does not pass (after the report is printed).
pub fn run(args: &Args) -> anyhow::Result<()> {
    match &args.command {
        Command::G1(args) => run_g1(args),
        Command::Rules => crate::print_json(&rfm_run::rules::RulesFile::this_program()),
    }
}

fn read_json<T: DeserializeOwned>(path: &Path, what: &str) -> anyhow::Result<T> {
    let text = std::fs::read_to_string(path)
        .with_context(|| format!("cannot read the {what} `{}`", path.display()))?;
    serde_json::from_str(&text)
        .with_context(|| format!("the {what} `{}` is not valid", path.display()))
}

fn run_g1(args: &G1Args) -> anyhow::Result<()> {
    let capture: OracleCapture = read_json(&args.oracle, "oracle capture")?;
    let table: CandidateTable = read_json(&args.candidate, "candidate table")?;
    let mapping: ColumnMapping = read_json(&args.mapping, "column mapping")?;
    let options = G1Options {
        example_cap: args.examples,
        ..G1Options::default()
    };
    let evidence: Option<EvidenceCapture> = args
        .evidence
        .as_deref()
        .map(|path| read_json(path, "evidence capture"))
        .transpose()?;
    let candidate = Candidate { table, mapping };
    let report = g1::evaluate_with_evidence(
        &capture,
        evidence.as_ref(),
        &args.scenario,
        &args.worksheet,
        Some(&candidate),
        &options,
    );
    crate::print_json(&report)?;
    if report.outcome != GateOutcome::Pass {
        bail!("{}", verdict(&report));
    }
    Ok(())
}

fn verdict(report: &G1Report) -> String {
    match (&report.not_evaluable, report.classes.is_empty()) {
        (Some(not_evaluable), _) => format!(
            "G1 cannot be evaluated ({}): {}",
            not_evaluable.reason, not_evaluable.message
        ),
        (None, true) => "G1 did not pass".to_owned(),
        (None, false) => format!(
            "G1 failed: {}",
            report
                .classes
                .iter()
                .map(|class| class.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}
