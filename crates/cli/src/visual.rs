//! `rayfin-migrate visual`.

use std::path::PathBuf;

use anyhow::Context as _;
use rfm_ir::oracle::OracleCapture;
use rfm_ir::visual::{Comparison, ComparisonSummary, VisualPlans};
use serde::Serialize;

/// Arguments of `visual`.
#[derive(Debug, clap::Args)]
pub struct Args {
    /// Path of the workbook (.twb or .twbx; the format is detected from the content).
    pub workbook: PathBuf,
    /// An oracle capture of the published workbook (`oracle capture --out`): "Automatic" mark
    /// types are taken from Tableau's report in it, and the plans are compared with the report.
    #[arg(long, value_name = "CAPTURE")]
    pub capture: Option<PathBuf>,
    /// Print only counts: worksheets by support level, layers by mark type and source,
    /// diagnostics by code and, with `--capture`, the totals of the comparison.
    #[arg(long)]
    pub summary: bool,
}

/// Stack size of the thread that resolves, plans and prints: formulas may nest deeply.
const STACK_BYTES: usize = 16 << 20;

/// What `visual` prints.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Output {
    plans: VisualPlans,
    #[serde(skip_serializing_if = "Option::is_none")]
    comparison: Option<Comparison>,
}

/// What `visual --summary` prints.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct SummaryOutput {
    summary: rfm_visual::Summary,
    #[serde(skip_serializing_if = "Option::is_none")]
    comparison: Option<ComparisonSummary>,
}

/// Extracts and resolves the workbook, plans every visible worksheet and prints the plans with
/// their diagnostics (`{"plans": …, "comparison": …}`) or, with `--summary`, the counts.
pub fn run(args: &Args) -> anyhow::Result<()> {
    let capture = args
        .capture
        .as_ref()
        .map(|path| -> anyhow::Result<OracleCapture> {
            let bytes = std::fs::read(path)
                .with_context(|| format!("cannot read capture {}", path.display()))?;
            serde_json::from_slice(&bytes)
                .with_context(|| format!("cannot parse capture {}", path.display()))
        })
        .transpose()?;
    let raw = rfm_tableau::open(&args.workbook)
        .with_context(|| format!("cannot read workbook {}", args.workbook.display()))?;
    let file = std::fs::File::open(&args.workbook)
        .with_context(|| format!("cannot reopen {}", args.workbook.display()))?;
    let content_sha256 = rfm_tableau::content_sha256(
        std::io::BufReader::new(file),
        &raw.source.file_name,
        &rfm_tableau::Limits::default(),
    )
    .context("cannot compute the content digest")?;
    let options = rfm_tableau::ExtractOptions {
        content_sha256: Some(content_sha256),
        ..rfm_tableau::ExtractOptions::default()
    };
    let extraction = rfm_tableau::extract_with(&raw, &options)
        .with_context(|| format!("cannot extract workbook {}", args.workbook.display()))?;
    let summary = args.summary;
    std::thread::Builder::new()
        .name("visual".to_owned())
        .stack_size(STACK_BYTES)
        .spawn(move || {
            let workbook = &extraction.workbook;
            let resolution = rfm_resolve::resolve(workbook);
            let plans = rfm_visual::plan(workbook, &resolution.model, capture.as_ref());
            let comparison = capture
                .as_ref()
                .map(|capture| rfm_visual::compare(&plans, &resolution.model, capture));
            if summary {
                crate::print_json(&SummaryOutput {
                    summary: rfm_visual::summarize(&plans),
                    comparison: comparison.map(|c| c.summary),
                })
            } else {
                crate::print_json(&Output { plans, comparison })
            }
        })
        .context("cannot start the planner thread")?
        .join()
        .map_err(|_| anyhow::anyhow!("the planner thread panicked"))?
}
