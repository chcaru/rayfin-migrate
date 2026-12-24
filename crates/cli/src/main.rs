//! `rayfin-migrate`: migrates BI workbooks into full-code Microsoft Fabric apps built on Rayfin.
//!
//! Output contract for every command: machine-readable JSON on stdout, human-readable progress
//! and errors on stderr, and a non-zero exit code on failure (1 for a failed command, 2 for a
//! usage error; `run` and `fleet run` exit with 3 when they passed only with accepted
//! deviations and with 5 when they passed but a gate lacked an input the user can give
//! ("passed, not fully evaluated"). The shared report dispatch also uses 5 when the report
//! was not fully compared or all visuals matched but other gates were not run. `oracle capture`
//! and `oracle evidence` exit with 4 when they ran out of time).

mod access;
mod assemble;
mod calc;
mod extract;
mod fabric;
mod fabric_items;
mod fleet;
mod fleet_organize;
mod fleet_run;
mod g3;
mod gate;
mod inspect;
mod layout;
mod licences;
mod migrate;
mod oracle;
mod power_bi;
mod repair;
mod resolve;
mod run;
mod sources;
mod visual;

use std::io::Write as _;
use std::process::ExitCode;

use anyhow::Context as _;
use clap::{CommandFactory as _, FromArgMatches as _, Parser, Subcommand};
use serde::Serialize;

#[cfg(test)]
// The imported Fabric stand-in resolves these names through the crate root.
use rfm_fabric::{Error, auth, http};

/// `--version`: the package version and the commit the binary was built from, the same string
/// as every scorecard's `tool.commit`; no timestamp, so that a build stays reproducible.
const VERSION: &str = concat!(
    env!("CARGO_PKG_VERSION"),
    " (",
    env!("RFM_BUILD_COMMIT"),
    ")"
);

#[derive(Debug, Parser)]
#[command(
    name = "rayfin-migrate",
    version = VERSION,
    about = "Migrate BI workbooks into full-code Microsoft Fabric (Rayfin) apps.",
    after_help = "Every command prints JSON on stdout; progress and errors go to stderr.\n\
                  A personal, unofficial project; not a Microsoft product."
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Print facts about a workbook file (.twb or .twbx) as JSON.
    Inspect(inspect::Args),
    /// Extract the workbook into the source IR and print it as JSON.
    Extract(extract::Args),
    /// Work with Tableau calculation formulas.
    Calc(calc::Args),
    /// Capture what a published Tableau view shows (the oracle).
    Oracle(oracle::Args),
    /// Act on a Microsoft Fabric workspace.
    Fabric(fabric::Args),
    /// Resolve the workbook into the semantic IR and print it as JSON.
    Resolve(resolve::Args),
    /// Run a validation gate.
    Gate(gate::Args),
    /// Plan every dashboard's zone rectangles and print the layout plan as JSON.
    Layout(layout::Args),
    /// Plan the chart of every visible worksheet and print the plans as JSON.
    Visual(visual::Args),
    /// Migrate a workbook's data path and check it against Tableau.
    Migrate(migrate::Args),
    /// Generate a Rayfin app from the workbook, build it and run the app gates.
    Assemble(assemble::Args),
    /// Run everything from a workbook to a gated, deployed and landed app.
    Run(Box<run::Args>),
    /// Fingerprint workbooks and find repeated implementations across a fleet.
    Fleet(fleet::Args),
    /// Hand what a run left to a finishing agent: its items, grouped by cause.
    Repair(repair::Args),
    /// Print the third-party data the tool bundles, its licences and the credits they require.
    Licences(licences::Args),
    /// List the sources the tool knows, with the state and the page of each, as JSON.
    Sources(sources::Args),
    /// Read an enhanced PBIR Power BI report (in progress: see docs/sources/power-bi.md).
    PowerBi(power_bi::Args),
    /// Read a Microsoft Access template package (in progress: see docs/sources/access.md).
    Access(access::Args),
}

fn main() -> ExitCode {
    // As `Cli::parse()`, keeping the matches: they say which files the command reads as
    // workbooks, whatever the command is.
    let matches = Cli::command().get_matches();
    let cli = match Cli::from_arg_matches(&matches) {
        Ok(cli) => cli,
        Err(error) => error.format(&mut Cli::command()).exit(),
    };
    let workbooks = sources::workbook_arguments(&Cli::command(), &matches);
    for workbook in &workbooks {
        if let Err(error) = sources::admit(workbook) {
            eprintln!("error: {error:#}");
            return ExitCode::FAILURE;
        }
    }
    let result = match &cli.command {
        Command::Inspect(args) => inspect::run(args).and_then(|report| print_json(&report)),
        Command::Extract(args) => extract::run(args).and_then(|output| print_json(&output)),
        Command::Calc(args) => calc::run(args),
        Command::Oracle(args) => match oracle::run(args) {
            Ok(code) => return code,
            Err(error) => Err(error),
        },
        Command::Fabric(args) => fabric::run(args),
        Command::Resolve(args) => resolve::run(args),
        Command::Gate(args) => gate::run(args),
        Command::Layout(args) => layout::run(args),
        Command::Visual(args) => visual::run(args),
        Command::Migrate(args) => migrate::run(args),
        Command::Assemble(args) => assemble::run(args),
        Command::Run(args) => match run::run(args) {
            Ok(code) => return code,
            Err(error) => Err(error),
        },
        Command::Fleet(args) => match fleet::run(args) {
            Ok(code) => return code,
            Err(error) => Err(error),
        },
        Command::Repair(args) => match repair::run(args) {
            Ok(code) => return code,
            Err(error) => Err(error),
        },
        Command::Licences(args) => licences::run(args),
        Command::Sources(args) => sources::run(args),
        Command::PowerBi(args) => match power_bi::run(args) {
            Ok(code) => return code,
            Err(error) => Err(error),
        },
        Command::Access(args) => access::run(args),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error:#}");
            for note in workbooks
                .iter()
                .filter_map(|path| sources::unknown_note(path))
            {
                eprintln!("note: {note}");
            }
            ExitCode::FAILURE
        }
    }
}

fn print_json(value: &impl Serialize) -> anyhow::Result<()> {
    let mut stdout = std::io::stdout().lock();
    serde_json::to_writer_pretty(&mut stdout, value).context("cannot write JSON to stdout")?;
    stdout
        .write_all(b"\n")
        .and_then(|()| stdout.flush())
        .context("cannot write to stdout")
}
