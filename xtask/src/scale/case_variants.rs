//! `cargo xtask scale case-variants`: which worksheets of the samples the `caseVariants` rule
//! blocks, on the shared staged copies, without restaging them.
//!
//! This reads each copy's staging result and its statistics document (`cargo xtask corpus
//! stats` computes it), and plans every sample's default scenario twice: as `migrate plan` does
//! without a Lakehouse (no statistics rule applies), and as `corpus run` does on the staged copy
//! (the statistics applied; `statistics:missing` where they are needed and absent). It lists the
//! worksheets the second blocks and the first plans. It reads only; the report (column and
//! worksheet names) is written under the output directory.

use std::collections::BTreeMap;
use std::path::PathBuf;

use anyhow::Context as _;
use rfm_fabric::g0::StagingResult;
use rfm_fabric::statistics::{Statistics, statistics_path};
use rfm_ir::oracle::OracleCapture;
use rfm_plan::{NameMap, PlanOptions};
use rfm_testkit::corpus;
use serde_json::json;

use super::{Common, out_dir, session};

/// What `scale case-variants` is asked to do.
#[derive(Debug, clap::Args)]
pub struct CaseVariantsArgs {
    #[command(flatten)]
    common: Common,
    /// The staging id prefix of the shared staged copies.
    #[arg(long, default_value = "p2")]
    staging_prefix: String,
    /// Only this sample; repeat. Default: every manifest workbook.
    #[arg(long = "id")]
    ids: Vec<String>,
    /// Where the captures are (`<id>.json`). Default: $RFM_CAPTURE_DIR, then corpus/captures.
    #[arg(long)]
    captures: Option<PathBuf>,
}

/// `scale case-variants`.
pub fn case_variants(args: &CaseVariantsArgs) -> anyhow::Result<()> {
    let s = session(&args.common)?;
    let manifest =
        corpus::Manifest::load(&corpus::manifest_path()).context("invalid corpus/manifest.toml")?;
    let ids: Vec<String> = if args.ids.is_empty() {
        manifest.workbooks.iter().map(|w| w.id.clone()).collect()
    } else {
        args.ids.clone()
    };
    let program = rfm_pipeline::run::statistics_program();

    let mut report = Vec::new();
    let (mut before_total, mut after_total) = (0, 0);
    for id in &ids {
        let staging_id = format!("{}_{id}", args.staging_prefix);
        let path = format!("Files/rfm/staging/{staging_id}/g0.json");
        let bytes = s
            .clients
            .onelake
            .read(&s.lakehouse_id, &path)?
            .with_context(|| format!("no staging result {path}"))?;
        let staging: StagingResult = serde_json::from_slice(&bytes)?;
        let path = statistics_path(&staging_id);
        let statistics: Option<Statistics> = s
            .clients
            .onelake
            .read(&s.lakehouse_id, &path)?
            .map(|bytes| serde_json::from_slice(&bytes))
            .transpose()?;
        let statistics = statistics.filter(|st| st.is_for(&staging));
        let current = statistics.as_ref().is_some_and(|st| st.ran(&program));
        let mut variants = Vec::new();
        for table in statistics.iter().flat_map(|st| &st.tables) {
            for column in &table.columns {
                if let (Some(distinct), Some(folded)) =
                    (column.distinct_count, column.case_folded_distinct_count)
                    && folded < distinct
                {
                    variants.push(format!(
                        "{}.{} ({distinct} -> {folded})",
                        table.delta_table, column.name
                    ));
                }
            }
        }

        let mut tables = rfm_pipeline::staged_tables(&staging);
        let before = plan(args, id, &tables, None)?;
        if let Some(statistics) = &statistics {
            rfm_pipeline::with_statistics(&mut tables, statistics);
        }
        let command = format!(
            "cargo xtask corpus stats --id {id} --staging-prefix {}",
            args.staging_prefix
        );
        let after = plan(args, id, &tables, Some(&command))?;
        let newly: BTreeMap<&String, &Vec<String>> = after
            .iter()
            .filter(|(name, blockers)| {
                !blockers.is_empty() && before.get(*name).is_some_and(Vec::is_empty)
            })
            .collect();
        let planned =
            |plan: &BTreeMap<String, Vec<String>>| plan.values().filter(|b| b.is_empty()).count();
        before_total += planned(&before);
        after_total += planned(&after);
        eprintln!(
            "{id}: statistics {}; {} text column(s) with case variants; planned {} -> {}; newly \
             blocked: {}",
            if current {
                "current"
            } else if statistics.is_some() {
                "from an older program"
            } else {
                "missing"
            },
            variants.len(),
            planned(&before),
            planned(&after),
            newly.len()
        );
        for (name, blockers) in &newly {
            eprintln!("{id}:   {name}: {}", blockers.join(", "));
        }
        report.push(json!({
            "id": id,
            "statisticsCurrent": current,
            "columnsWithVariants": variants,
            "plannedBefore": planned(&before),
            "plannedAfter": planned(&after),
            "newlyBlocked": newly,
        }));
    }
    eprintln!("total: planned {before_total} -> {after_total}");
    let out = out_dir(&args.common).join("case-variants.json");
    std::fs::create_dir_all(out.parent().unwrap_or(&out))?;
    std::fs::write(
        &out,
        serde_json::to_vec_pretty(&json!({ "samples": report }))?,
    )?;
    eprintln!("scale: wrote {}", out.display());
    Ok(())
}
/// Each visible worksheet of a sample's default scenario and the constructs that block it,
/// planned on this staging result as `corpus run` plans it.
fn plan(
    args: &CaseVariantsArgs,
    id: &str,
    tables: &[rfm_plan::StagedTable],
    statistics_command: Option<&str>,
) -> anyhow::Result<BTreeMap<String, Vec<String>>> {
    let loaded = rfm_pipeline::load(&corpus::workbook_path(id))?;
    let steps = capture(args, id)
        .and_then(|c| {
            c.scenario(rfm_pipeline::run::DEFAULT_SCENARIO)
                .map(|s| s.steps.clone())
        })
        .unwrap_or_default();
    let model = rfm_pipeline::scenario::apply(
        &loaded.resolution.model,
        rfm_pipeline::run::DEFAULT_SCENARIO,
        &steps,
    )?;
    let mut names = NameMap::from_staged(&loaded.workbook, tables);
    if let Some(command) = statistics_command {
        names = names.on_staged_copy(command);
    }
    let planning = rfm_plan::plan(&model, &names, &PlanOptions::default());
    let report = rfm_pipeline::plan_report(&loaded.file_name, &planning.plan);
    Ok(report
        .worksheets
        .into_iter()
        .map(|w| {
            let mut blockers: Vec<String> = if w.planned {
                Vec::new()
            } else {
                w.blockers.into_iter().map(|b| b.construct).collect()
            };
            blockers.sort();
            blockers.dedup();
            (w.name, blockers)
        })
        .collect())
}

fn capture(args: &CaseVariantsArgs, id: &str) -> Option<OracleCapture> {
    let dirs: Vec<PathBuf> = match &args.captures {
        Some(dir) => vec![dir.clone()],
        None => std::env::var_os(corpus::CAPTURE_DIR_ENV)
            .filter(|dir| !dir.is_empty())
            .map(PathBuf::from)
            .into_iter()
            .chain([corpus::captures_dir()])
            .collect(),
    };
    let path = dirs
        .into_iter()
        .map(|dir| dir.join(format!("{id}.json")))
        .find(|path| path.is_file())?;
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}
