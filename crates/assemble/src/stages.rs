//! The offline stages in front of the builder: extract, resolve, plan the layout and the visuals,
//! and read the images the dashboards show.

use std::collections::BTreeMap;
use std::path::Path;

use rfm_ir::Diagnostics;
use rfm_ir::layout::{LayoutPlan, PageKind, PixelSize, ZoneContent};
use rfm_ir::oracle::OracleCapture;
use rfm_ir::semantic::SemanticModel;
use rfm_ir::visual::VisualPlans;
use rfm_ir::workbook::Workbook;

use crate::Inputs;

/// Stack size of the thread that resolves and plans: formulas may nest deeply.
const STACK_BYTES: usize = 16 << 20;

/// Largest image the builder embeds.
const MAX_IMAGE_BYTES: u64 = 16 << 20;

/// A failure of an offline stage.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The workbook cannot be read.
    #[error("cannot read workbook {path}: {source}")]
    Read {
        /// The workbook.
        path: String,
        /// Why.
        source: rfm_tableau::Error,
    },
    /// The workbook cannot be extracted.
    #[error("cannot extract workbook {path}: {source}")]
    Extract {
        /// The workbook.
        path: String,
        /// Why.
        source: rfm_tableau::ExtractError,
    },
    /// The planning thread failed.
    #[error("the planning thread failed: {0}")]
    Thread(String),
}

/// Everything the builder reads, produced by the offline stages.
#[derive(Debug)]
pub struct Prepared {
    /// The workbook.
    pub workbook: Workbook,
    /// Its semantic IR.
    pub model: SemanticModel,
    /// Its layout plan, at the sizes the capture saw for dashboards without a fixed size and for
    /// worksheet tabs.
    pub layout: LayoutPlan,
    /// Diagnostics of extraction, resolution and layout planning.
    pub diagnostics: Diagnostics,
    /// Its visual plans.
    pub visual: VisualPlans,
    /// The packaged images the dashboards show, by their path in the package.
    pub assets: BTreeMap<String, Vec<u8>>,
}

impl Prepared {
    /// The builder's inputs.
    #[must_use]
    pub fn inputs<'a>(&'a self, capture: Option<&'a OracleCapture>) -> Inputs<'a> {
        Inputs {
            workbook: &self.workbook,
            model: &self.model,
            layout: &self.layout,
            visual: &self.visual,
            capture,
            evidence: None,
            assets: &self.assets,
            data: None,
            maps: false,
        }
    }
}

/// Runs extract, resolve, layout and visual planning on a workbook file.
///
/// # Errors
///
/// When the workbook cannot be read or extracted, or the planning thread fails.
pub fn prepare(path: &Path, capture: Option<&OracleCapture>) -> Result<Prepared, Error> {
    prepare_with_tabs(path, capture, &BTreeMap::new())
}

/// [`prepare`], with each worksheet tab named in `tabs` planned at the size given there rather
/// than at the capture's viewport. Tableau draws a worksheet shown alone to fill its window, so a
/// tab has no size of its own: plan it at the window of the view it is compared with.
///
/// # Errors
///
/// As [`prepare`].
pub fn prepare_with_tabs(
    path: &Path,
    capture: Option<&OracleCapture>,
    tabs: &BTreeMap<String, PixelSize>,
) -> Result<Prepared, Error> {
    let display = path.display().to_string();
    let limits = rfm_tableau::Limits::default();
    let read_error = |source| Error::Read {
        path: display.clone(),
        source,
    };
    let raw = rfm_tableau::open(path).map_err(read_error)?;
    let content_sha256 = std::fs::File::open(path)
        .map_err(|e| read_error(rfm_tableau::Error::Io(e)))
        .and_then(|file| {
            rfm_tableau::content_sha256(
                std::io::BufReader::new(file),
                &raw.source.file_name,
                &limits,
            )
            .map_err(read_error)
        })?;
    let options = rfm_tableau::ExtractOptions {
        content_sha256: Some(content_sha256),
        ..rfm_tableau::ExtractOptions::default()
    };
    let extraction =
        rfm_tableau::extract_with(&raw, &options).map_err(|source| Error::Extract {
            path: display.clone(),
            source,
        })?;

    let mut prepared = std::thread::scope(|scope| {
        std::thread::Builder::new()
            .name("plan".to_owned())
            .stack_size(STACK_BYTES)
            .spawn_scoped(scope, || {
                plan(extraction.workbook, extraction.diagnostics, capture, tabs)
            })
            .map_err(|e| Error::Thread(e.to_string()))?
            .join()
            .map_err(|_| Error::Thread("the planning thread panicked".to_owned()))
    })?;

    if raw.source.packaged {
        let wanted: Vec<String> = prepared
            .layout
            .dashboards
            .iter()
            .flat_map(|d| &d.zones)
            .flat_map(|z| match &z.content {
                Some(ZoneContent::Image {
                    asset: Some(asset), ..
                }) => vec![asset.clone()],
                Some(ZoneContent::Button { states, .. }) => {
                    states.iter().filter_map(|s| s.asset.clone()).collect()
                }
                _ => Vec::new(),
            })
            .collect();
        for name in wanted {
            if prepared.assets.contains_key(&name) {
                continue;
            }
            let Ok(file) = std::fs::File::open(path) else {
                continue;
            };
            let read = rfm_tableau::with_asset_reader(
                std::io::BufReader::new(file),
                &name,
                &limits,
                |reader, size| {
                    if size > MAX_IMAGE_BYTES {
                        return None;
                    }
                    let mut bytes = Vec::new();
                    reader.read_to_end(&mut bytes).ok().map(|_| bytes)
                },
            );
            if let Ok(Some(bytes)) = read {
                prepared.assets.insert(name, bytes);
            }
        }
    }
    Ok(prepared)
}

fn plan(
    workbook: Workbook,
    mut diagnostics: Diagnostics,
    capture: Option<&OracleCapture>,
    tabs: &BTreeMap<String, PixelSize>,
) -> Prepared {
    let resolution = rfm_resolve::resolve(&workbook);
    for diagnostic in resolution.diagnostics.iter() {
        diagnostics.push(diagnostic.clone());
    }
    let model = resolution.model;
    let mut options = rfm_layout::Options::default();
    let mut planning = rfm_layout::plan(&workbook, &model, &options);
    if let Some(capture) = capture {
        options.targets = rfm_layout::compare::rendered_sizes(&planning.plan, capture);
        options.members = rfm_layout::compare::members(capture);
    }
    for page in &planning.plan.dashboards {
        if page.page == PageKind::Worksheet
            && let Some(size) = tabs.get(&page.name)
        {
            options.targets.insert(page.id.clone(), *size);
        }
    }
    if !options.targets.is_empty() || !options.members.is_empty() {
        planning = rfm_layout::plan(&workbook, &model, &options);
    }
    for diagnostic in planning.diagnostics.iter() {
        diagnostics.push(diagnostic.clone());
    }
    let visual = rfm_visual::plan(&workbook, &model, capture);
    Prepared {
        workbook,
        model,
        layout: planning.plan,
        diagnostics,
        visual,
        assets: BTreeMap::new(),
    }
}
