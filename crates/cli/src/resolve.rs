//! `rayfin-migrate resolve`.

use std::path::PathBuf;

use anyhow::Context as _;

/// Arguments of `resolve`.
#[derive(Debug, clap::Args)]
pub struct Args {
    /// Path of the workbook (.twb or .twbx; the format is detected from the content).
    pub workbook: PathBuf,
    /// Print only counts: calculations by level, stage and volatility, worksheet reachability,
    /// filters by stage and kind, column instances by derivation, diagnostics by code.
    #[arg(long)]
    pub summary: bool,
}

/// Stack size of the thread that resolves and prints: formulas may nest up to
/// [`rfm_calc::MAX_DEPTH`] levels, and the analysis and the JSON writer recurse with them.
const STACK_BYTES: usize = 16 << 20;

/// Extracts and resolves the workbook, then prints the semantic IR with the resolver's
/// diagnostics (`{"model": …, "diagnostics": […]}`) or, with `--summary`, the counts.
pub fn run(args: &Args) -> anyhow::Result<()> {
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
        .name("resolve".to_owned())
        .stack_size(STACK_BYTES)
        .spawn(move || {
            let resolution = rfm_resolve::resolve(&extraction.workbook);
            if summary {
                crate::print_json(&rfm_resolve::summarize(&resolution))
            } else {
                crate::print_json(&resolution)
            }
        })
        .context("cannot start the resolver thread")?
        .join()
        .map_err(|_| anyhow::anyhow!("the resolver thread panicked"))?
}
