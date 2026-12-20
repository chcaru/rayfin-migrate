//! `rayfin-migrate layout`.

use std::collections::BTreeMap;
use std::path::PathBuf;

use anyhow::Context as _;
use rfm_ir::Diagnostics;
use rfm_ir::layout::{GeometrySource, LayoutPlan};
use rfm_ir::oracle::OracleCapture;
use rfm_layout::compare::{Comparison, Counts};
use serde::Serialize;

/// Arguments of `layout`.
#[derive(Debug, clap::Args)]
pub struct Args {
    /// Path of the workbook (.twb or .twbx; the format is detected from the content).
    pub workbook: PathBuf,
    /// An oracle capture of the published workbook (`rayfin-migrate oracle capture`): compare
    /// the plan with the rectangles Tableau drew. Dashboards that are not fixed-size are then
    /// planned at the size Tableau drew them.
    #[arg(long, value_name = "CAPTURE")]
    pub capture: Option<PathBuf>,
    /// Print only counts: zones by kind and by geometry source, diagnostics by code and, with
    /// `--capture`, the comparison totals.
    #[arg(long)]
    pub summary: bool,
}

/// Stack size of the thread that resolves, plans and prints (see `resolve`).
const STACK_BYTES: usize = 16 << 20;

/// Everything `layout` prints without `--summary`.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Output {
    plan: LayoutPlan,
    diagnostics: Diagnostics,
    #[serde(skip_serializing_if = "Option::is_none")]
    comparison: Option<Comparison>,
}

/// What `layout --summary` prints.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Summary {
    dashboards: usize,
    zones: usize,
    kinds: BTreeMap<String, usize>,
    geometry: BTreeMap<String, usize>,
    diagnostics: BTreeMap<String, usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    comparison: Option<ComparisonSummary>,
}

/// Comparison totals with the distribution of edge differences over every dashboard.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ComparisonSummary {
    totals: Counts,
    edge_differences: BTreeMap<i64, usize>,
    not_captured: usize,
}

/// Extracts, resolves and plans the workbook, then prints the plan with the planner's
/// diagnostics (`{"plan": …, "diagnostics": […], "comparison": …}`) or, with `--summary`, the
/// counts.
pub fn run(args: &Args) -> anyhow::Result<()> {
    let capture = args
        .capture
        .as_ref()
        .map(|path| -> anyhow::Result<OracleCapture> {
            let file = std::fs::File::open(path)
                .with_context(|| format!("cannot read capture {}", path.display()))?;
            serde_json::from_reader(std::io::BufReader::new(file))
                .with_context(|| format!("{} is not an oracle capture", path.display()))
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
        .name("layout".to_owned())
        .stack_size(STACK_BYTES)
        .spawn(move || {
            let workbook = &extraction.workbook;
            let model = rfm_resolve::resolve(workbook).model;
            let mut options = rfm_layout::Options::default();
            let mut planning = rfm_layout::plan(workbook, &model, &options);
            let comparison = capture.map(|capture| {
                options.targets = rfm_layout::compare::rendered_sizes(&planning.plan, &capture);
                options.members = rfm_layout::compare::members(&capture);
                if !options.targets.is_empty() || !options.members.is_empty() {
                    planning = rfm_layout::plan(workbook, &model, &options);
                }
                rfm_layout::compare(&planning.plan, &capture)
            });
            if summary {
                crate::print_json(&summarize(&planning, comparison.as_ref()))
            } else {
                crate::print_json(&Output {
                    plan: planning.plan,
                    diagnostics: planning.diagnostics,
                    comparison,
                })
            }
        })
        .context("cannot start the layout thread")?
        .join()
        .map_err(|_| anyhow::anyhow!("the layout thread panicked"))?
}

fn summarize(planning: &rfm_layout::Planning, comparison: Option<&Comparison>) -> Summary {
    let plan = &planning.plan;
    let mut kinds = BTreeMap::new();
    let mut geometry = BTreeMap::new();
    for zone in plan
        .dashboards
        .iter()
        .flat_map(|dashboard| &dashboard.zones)
    {
        let kind = serde_json::to_value(&zone.kind)
            .ok()
            .and_then(|value| value.as_str().map(str::to_owned))
            .unwrap_or_else(|| "unknown".to_owned());
        *kinds.entry(kind).or_default() += 1;
        let source = match zone.geometry {
            GeometrySource::Stored => "stored",
            GeometrySource::Solved => "solved",
            GeometrySource::Estimated => "estimated",
        };
        *geometry.entry(source.to_owned()).or_default() += 1;
    }
    let mut diagnostics = BTreeMap::new();
    for diagnostic in planning.diagnostics.iter() {
        *diagnostics
            .entry(diagnostic.code.as_str().to_owned())
            .or_default() += 1;
    }
    let comparison = comparison.map(|comparison| {
        let mut edge_differences = BTreeMap::new();
        for (difference, count) in comparison
            .dashboards
            .iter()
            .flat_map(|dashboard| &dashboard.edge_differences)
        {
            *edge_differences.entry(*difference).or_default() += count;
        }
        ComparisonSummary {
            totals: comparison.totals.clone(),
            edge_differences,
            not_captured: comparison.not_captured.len(),
        }
    });
    Summary {
        dashboards: plan.dashboards.len(),
        zones: kinds.values().sum(),
        kinds,
        geometry,
        diagnostics,
        comparison,
    }
}
