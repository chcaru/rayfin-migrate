//! `cargo xtask corpus evidence ...`: capture what Tableau renders for the corpus views.
//!
//! Each view's evidence is written to `<dir>/<id>.evidence.json` with its screenshots in
//! `<dir>/<id>.evidence/`, where `<dir>` is `corpus/captures` (gitignored) unless `--out-dir`
//! says otherwise. This is separate from `corpus capture`, so data captures stay as they are.
//! Partial evidence is written too; what failed is printed. Views are captured one at a time,
//! each with its own browser, which the harness removes afterwards.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context as _, ensure};
use rfm_testkit::corpus::{self, Entry};
use rfm_validate::oracle::{EvidenceRequest, ScreenshotTarget, capture_evidence};

/// Captures the evidence of the selected corpus views (every manifest workbook when `only` is
/// `None`) into `out_dir` (`corpus/captures` when `None`).
pub fn run(only: Option<&str>, out_dir: Option<&Path>) -> anyhow::Result<()> {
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
    let dir = out_dir.map_or_else(corpus::captures_dir, Path::to_path_buf);
    fs::create_dir_all(&dir).with_context(|| format!("cannot create {}", dir.display()))?;

    let mut failed = Vec::new();
    for entry in entries {
        if let Err(error) = capture_one(entry, &dir) {
            eprintln!("error: {}: {error:#}", entry.id);
            failed.push(entry.id.as_str());
        }
    }
    ensure!(
        failed.is_empty(),
        "{} evidence capture(s) failed: {}",
        failed.len(),
        failed.join(", ")
    );
    Ok(())
}

fn capture_one(entry: &Entry, dir: &Path) -> anyhow::Result<()> {
    let id = entry.id.clone();
    eprintln!("{id}: capturing evidence of {}", entry.source_page);
    let screenshots: PathBuf = dir.join(format!("{id}.evidence"));
    if screenshots.exists() {
        fs::remove_dir_all(&screenshots)
            .with_context(|| format!("cannot clear {}", screenshots.display()))?;
    }
    let mut request = EvidenceRequest::new(entry.source_page.clone());
    let prefix = id.clone();
    request.options.progress = Some(Arc::new(move |line: &str| eprintln!("{prefix}: {line}")));
    request.evidence.screenshots = Some(ScreenshotTarget {
        dir: screenshots,
        reference_prefix: format!("{id}.evidence/"),
    });
    let evidence = capture_evidence(&request).context("evidence capture failed")?;

    let failures = evidence.failures();
    for failure in &failures {
        eprintln!("{id}: partial: {failure}");
    }
    let sheets = evidence
        .scenarios
        .iter()
        .flat_map(|scenario| &scenario.sheets)
        .count();

    let path = dir.join(format!("{id}.evidence.json"));
    let mut json = serde_json::to_vec_pretty(&evidence).context("cannot serialize the evidence")?;
    json.push(b'\n');
    let mut partial = path.as_os_str().to_owned();
    partial.push(".part");
    fs::write(&partial, &json).with_context(|| format!("cannot write {}", path.display()))?;
    fs::rename(&partial, &path).with_context(|| format!("cannot replace {}", path.display()))?;
    eprintln!(
        "{id}: wrote {}: {sheets} sheet(s), {} failure(s)",
        path.display(),
        failures.len()
    );
    Ok(())
}
