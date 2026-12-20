//! `cargo xtask corpus capture ...`: cache oracle captures of the corpus views for tests.
//!
//! Each capture is written to `corpus/captures/<id>.json` (gitignored). Partial captures are
//! written too (a story-only view yields layout but no worksheet data); what failed is printed.
//! Captures run one at a time, each with its own browser, which the harness removes afterwards.

use std::fs;
use std::sync::Arc;

use anyhow::{Context as _, ensure};
use rfm_testkit::corpus::{self, Entry};
use rfm_validate::oracle::{CaptureRequest, capture};

/// Captures the selected corpus views (every manifest workbook when `only` is `None`).
pub fn run(only: Option<&str>) -> anyhow::Result<()> {
    let manifest =
        corpus::Manifest::load(&corpus::manifest_path()).context("invalid corpus/manifest.toml")?;
    let entries: Vec<&Entry> = match only {
        Some(id) => vec![
            manifest
                .get(id)
                .with_context(|| format!("no workbook `{id}` in the corpus manifest"))?,
        ],
        None => manifest.workbooks.iter().collect(),
    };
    let dir = corpus::captures_dir();
    fs::create_dir_all(&dir).with_context(|| format!("cannot create {}", dir.display()))?;

    let mut failed = Vec::new();
    for entry in entries {
        if let Err(error) = capture_one(entry) {
            eprintln!("error: {}: {error:#}", entry.id);
            failed.push(entry.id.as_str());
        }
    }
    ensure!(
        failed.is_empty(),
        "{} capture(s) failed: {}",
        failed.len(),
        failed.join(", ")
    );
    Ok(())
}

fn capture_one(entry: &Entry) -> anyhow::Result<()> {
    let id = entry.id.clone();
    eprintln!("{id}: capturing {}", entry.source_page);
    let mut request = CaptureRequest::new(entry.source_page.clone());
    let prefix = id.clone();
    request.options.progress = Some(Arc::new(move |line: &str| eprintln!("{prefix}: {line}")));
    let capture = capture(&request).context("capture failed")?;

    let failures = capture.failures();
    for failure in &failures {
        eprintln!("{id}: partial: {failure}");
    }
    let sheets: Vec<_> = capture
        .scenarios
        .iter()
        .flat_map(|scenario| &scenario.sheets)
        .collect();
    let objects: usize = sheets.iter().map(|sheet| sheet.objects.len()).sum();
    let worksheets: usize = sheets.iter().map(|sheet| sheet.worksheets.len()).sum();

    let path = corpus::capture_path(&id);
    let mut json = serde_json::to_vec_pretty(&capture).context("cannot serialize the capture")?;
    json.push(b'\n');
    let mut partial = path.as_os_str().to_owned();
    partial.push(".part");
    fs::write(&partial, &json).with_context(|| format!("cannot write {}", path.display()))?;
    fs::rename(&partial, &path).with_context(|| format!("cannot replace {}", path.display()))?;
    eprintln!(
        "{id}: wrote corpus/captures/{id}.json: {} sheet(s), {objects} dashboard object(s), \
         {worksheets} worksheet(s), {} failure(s)",
        sheets.len(),
        failures.len()
    );
    Ok(())
}
