//! `rayfin-migrate calc`: commands on Tableau calculation formulas.

use std::io::Read as _;
use std::path::PathBuf;

use anyhow::{Context as _, bail};
use rfm_calc::{Features, Reference};
use rfm_ir::Diagnostics;
use rfm_ir::calc::{Comment, Expr};
use serde::Serialize;

/// Arguments of `calc`.
#[derive(Debug, clap::Args)]
pub struct Args {
    #[command(subcommand)]
    command: CalcCommand,
}

#[derive(Debug, clap::Subcommand)]
enum CalcCommand {
    /// Parse one formula and print its syntax tree, references, features and diagnostics.
    ///
    /// Exits with 1 (after printing the JSON) when the formula has errors.
    Parse(ParseArgs),
}

#[derive(Debug, clap::Args)]
#[group(required = true, multiple = false)]
struct ParseArgs {
    /// The formula text (quote it for the shell; `--` before a formula that starts with `-`).
    #[arg(allow_hyphen_values = true)]
    formula: Option<String>,
    /// Read the formula from a UTF-8 file instead.
    #[arg(long, value_name = "PATH")]
    file: Option<PathBuf>,
}

/// What `calc parse` prints.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ParseReport<'a> {
    /// The formula as read.
    formula: &'a str,
    /// Whether the formula parsed without errors (warnings allowed).
    ok: bool,
    /// The syntax tree; absent only when the formula is empty or too large.
    expr: Option<&'a Expr>,
    /// The comments, in order, with their spans.
    comments: &'a [Comment],
    /// The formula in canonical form (comments dropped).
    canonical: Option<String>,
    /// The fields and parameters referenced, in first-appearance order.
    references: Vec<Reference>,
    /// What the formula contains.
    features: Option<Features>,
    /// Errors first, then warnings and notes, each with its span, line and column.
    diagnostics: &'a Diagnostics,
}

/// Stack size of the thread that parses and prints: a formula may nest up to
/// [`rfm_calc::MAX_DEPTH`] levels, and the printer and the JSON writer recurse with it.
const STACK_BYTES: usize = 16 << 20;

/// Runs `calc`.
pub fn run(args: &Args) -> anyhow::Result<()> {
    match &args.command {
        CalcCommand::Parse(args) => {
            let formula = read_formula(args)?;
            std::thread::Builder::new()
                .name("calc-parse".to_owned())
                .stack_size(STACK_BYTES)
                .spawn(move || parse(&formula))
                .context("cannot start the parser thread")?
                .join()
                .map_err(|_| anyhow::anyhow!("the parser thread panicked"))?
        }
    }
}

fn read_formula(args: &ParseArgs) -> anyhow::Result<String> {
    let Some(path) = &args.file else {
        return Ok(args.formula.clone().unwrap_or_default());
    };
    let file =
        std::fs::File::open(path).with_context(|| format!("cannot open {}", path.display()))?;
    // Read at most one byte more than the parser accepts, so a huge file is not loaded whole.
    let max = rfm_calc::MAX_INPUT_BYTES;
    let mut bytes = Vec::new();
    file.take(u64::try_from(max + 1).unwrap_or(u64::MAX))
        .read_to_end(&mut bytes)
        .with_context(|| format!("cannot read {}", path.display()))?;
    if bytes.len() > max {
        bail!(
            "{} is larger than {max} bytes, the longest formula accepted",
            path.display()
        );
    }
    let text = String::from_utf8(bytes)
        .map_err(|_| anyhow::anyhow!("{} is not UTF-8 text", path.display()))?;
    Ok(text.strip_prefix('\u{feff}').unwrap_or(&text).to_owned())
}

fn parse(formula: &str) -> anyhow::Result<()> {
    let parsed = rfm_calc::parse(formula);
    let report = ParseReport {
        formula,
        ok: !parsed.has_errors(),
        expr: parsed.expr.as_ref(),
        comments: &parsed.comments,
        canonical: parsed.expr.as_ref().map(rfm_calc::print),
        references: parsed
            .expr
            .as_ref()
            .map(rfm_calc::references)
            .unwrap_or_default(),
        features: parsed.expr.as_ref().map(rfm_calc::features),
        diagnostics: &parsed.diagnostics,
    };
    crate::print_json(&report)?;
    let errors = parsed
        .diagnostics
        .iter()
        .filter(|d| d.severity == rfm_ir::Severity::Error)
        .count();
    if errors > 0 {
        bail!(
            "the formula has {errors} error{}",
            if errors == 1 { "" } else { "s" }
        );
    }
    Ok(())
}
