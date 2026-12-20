//! `rayfin-migrate extract`.

use std::collections::BTreeMap;
use std::path::PathBuf;

use anyhow::Context as _;
use serde::Serialize;

/// Arguments of `extract`.
#[derive(Debug, clap::Args)]
pub struct Args {
    /// Path of the workbook (.twb or .twbx; the format is detected from the content).
    pub workbook: PathBuf,
    /// Print only the coverage report and a summary of the diagnostics, not the workbook.
    #[arg(long)]
    pub coverage: bool,
}

/// What `extract` prints: the source IR with every diagnostic, or with `--coverage` the
/// coverage report with a summary of the diagnostics.
#[derive(Debug, Serialize)]
#[serde(untagged)]
enum Output<W, D, C> {
    #[serde(rename_all = "camelCase")]
    Workbook { workbook: W, diagnostics: D },
    #[serde(rename_all = "camelCase")]
    Coverage {
        file_name: String,
        coverage: C,
        diagnostics: Summary,
    },
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Summary {
    total: usize,
    /// Count per severity.
    by_severity: BTreeMap<String, usize>,
    /// Count per code, with the code's meaning.
    by_code: BTreeMap<String, CodeCount>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct CodeCount {
    count: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    meaning: Option<&'static str>,
}

/// Reads and extracts the workbook.
pub fn run(args: &Args) -> anyhow::Result<impl Serialize + use<>> {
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

    if !args.coverage {
        return Ok(Output::Workbook {
            workbook: extraction.workbook,
            diagnostics: extraction.diagnostics,
        });
    }
    let mut by_severity = BTreeMap::new();
    let mut by_code: BTreeMap<String, CodeCount> = BTreeMap::new();
    for diagnostic in extraction.diagnostics.iter() {
        let severity = serde_json::to_value(diagnostic.severity)
            .context("cannot serialize a severity")?
            .as_str()
            .unwrap_or_default()
            .to_owned();
        *by_severity.entry(severity).or_insert(0) += 1;
        let code = diagnostic.code.as_str();
        by_code
            .entry(code.to_owned())
            .or_insert_with(|| CodeCount {
                count: 0,
                meaning: rfm_tableau::extract::codes::CODES
                    .iter()
                    .find(|info| info.code.as_str() == code)
                    .map(|info| info.meaning),
            })
            .count += 1;
    }
    Ok(Output::Coverage {
        file_name: raw.source.file_name,
        coverage: extraction.coverage,
        diagnostics: Summary {
            total: extraction.diagnostics.len(),
            by_severity,
            by_code,
        },
    })
}
