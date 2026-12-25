use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
    process::ExitCode,
};

use rfm_ir::gates::{
    ReportCoverage, ReportEvidenceStatus, ReportExclusion, ReportExclusionReason as Excluded,
    ReportMatchEvidence, ReportMeasure, ReportMissingReason, ReportPageInput, ReportScope,
    ReportVisual, ReportVisualOutcome as Outcome, ReportVisualReason as Reason, ReportWindowCheck,
    ToolIdentity, report_source_digest,
};
use rfm_pipeline::run::source::{ReportCapture, ReportInput, SourceRun};
use rfm_powerbi::{
    comparison::{
        Capture, WindowCheck,
        join::{
            self, AppRequest, ComparisonProject, CountPlan, Evidence, QueryBoundary, Reply,
            VisualResult,
        },
    },
    inventory::Disposition,
};
use rfm_run::{Error, ReportComparison};

#[cfg(test)]
mod tests;

#[derive(Debug, clap::Args)]
pub(super) struct Args {
    /// Project folder with one .pbip shortcut, an explicit .pbip, or a definition.pbir.
    project: PathBuf,
    /// Directory for the JSON and HTML scorecards.
    #[arg(long)]
    out: PathBuf,
    /// Optional versioned Power BI capture. It does not attest a published definition.
    #[arg(long)]
    capture: Option<PathBuf>,
}

macro_rules! rule_files {
    ($($path:literal),+ $(,)?) => {
        &[$(($path, include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../", $path)).as_slice())),+]
    };
}

const RULES: &[(&str, &[u8])] = rule_files![
    "crates/cli/src/power_bi/report.rs",
    "crates/powerbi/src/project.rs",
    "crates/powerbi/src/read.rs",
    "crates/powerbi/src/visual.rs",
    "crates/powerbi/src/produce.rs",
    "crates/powerbi/src/produce/binding.rs",
    "crates/powerbi/src/comparison/capture.rs",
    "crates/powerbi/src/comparison/capture/check.rs",
    "crates/powerbi/src/comparison/capture/wire.rs",
    "crates/powerbi/src/comparison/join.rs",
    "crates/powerbi/src/comparison/join/scope.rs",
    "crates/powerbi/src/comparison/join/state.rs",
    "crates/powerbi/src/comparison/join/result.rs",
    "crates/powerbi/src/comparison/join/result/projection.rs",
    "crates/powerbi/src/comparison/values.rs",
    "crates/powerbi/src/comparison/values/matching.rs",
    "crates/powerbi/src/comparison/values/seam.rs",
    "crates/powerbi/src/comparison/values/window.rs",
    "crates/powerbi/src/budget.rs",
    "crates/powerbi/src/codes.rs",
    "crates/powerbi/src/comparison.rs",
    "crates/powerbi/src/dax_token.rs",
    "crates/powerbi/src/decode.rs",
    "crates/powerbi/src/error.rs",
    "crates/powerbi/src/facts.rs",
    "crates/powerbi/src/inventory.rs",
    "crates/powerbi/src/inventory/model.rs",
    "crates/powerbi/src/json.rs",
    "crates/powerbi/src/limits.rs",
    "crates/powerbi/src/model.rs",
    "crates/powerbi/src/model/binding.rs",
    "crates/powerbi/src/model/definition.rs",
    "crates/powerbi/src/model/definition/context.rs",
    "crates/powerbi/src/model/definition/graph.rs",
    "crates/powerbi/src/model/keys.rs",
    "crates/powerbi/src/order.rs",
    "crates/powerbi/src/predicate.rs",
    "crates/powerbi/src/produce/dax.rs",
    "crates/powerbi/src/produce/filters.rs",
    "crates/powerbi/src/produce/grammar.rs",
    "crates/powerbi/src/produce/number_format.rs",
    "crates/powerbi/src/produce/query.rs",
    "crates/powerbi/src/produce/record.rs",
    "crates/powerbi/src/query.rs",
    "crates/powerbi/src/report_json.rs",
    "crates/powerbi/src/slicer.rs",
    "crates/powerbi/src/tmdl.rs",
];

pub(super) fn run(args: &Args) -> anyhow::Result<ExitCode> {
    let resolved;
    let mut file = args.project.as_path();
    if file.file_name().is_none() {
        resolved = std::path::absolute(file)
            .map_err(|_| anyhow::anyhow!("Cannot resolve the Power BI project path."))?;
        file = &resolved;
        anyhow::ensure!(
            file.file_name().is_some(),
            "Power BI project path has no file name."
        );
    }
    crate::run::dispatch(
        SourceRun::Report(ReportInput {
            file,
            out: &args.out,
            capture: args
                .capture
                .as_deref()
                .map_or(ReportCapture::Missing, ReportCapture::File),
            tool: ToolIdentity {
                version: env!("CARGO_PKG_VERSION").to_owned(),
                commit: crate::run::BUILD_COMMIT.to_owned(),
            },
        }),
        |input, bytes| {
            compare(input, bytes, |project, evidence| {
                project.compare_offline(evidence, &mut Offline)
            })
        },
        RULES,
    )
}

struct Offline;

const NOT_RUN: Reply = Reply {
    revision: join::Revision::Unpublished,
    result: Err(join::QueryFailure::NotRun),
};

impl QueryBoundary for Offline {
    fn app(&mut self, _: AppRequest<'_>) -> Reply {
        NOT_RUN
    }

    fn count(&mut self, _: CountPlan<'_>) -> Reply {
        NOT_RUN
    }
}

fn compare(
    input: &ReportInput<'_>,
    bytes: Option<&[u8]>,
    judge: impl FnOnce(&ComparisonProject, Evidence<'_>) -> join::ReportComparison,
) -> Result<ReportComparison, Error> {
    let project = super::at_entry(input.file, ComparisonProject::open).and_then(|result| {
        result.map_err(|error| match error {
            join::OpenError::Project(error) => super::project_error(error),
            error => error.into(),
        })
    });
    compare_opened(project, bytes, judge)
}

fn compare_opened(
    project: anyhow::Result<ComparisonProject>,
    bytes: Option<&[u8]>,
    judge: impl FnOnce(&ComparisonProject, Evidence<'_>) -> join::ReportComparison,
) -> Result<ReportComparison, Error> {
    let project = project.map_err(|error| Error::Step(error.to_string()))?;
    let capture = bytes.and_then(|bytes| match Capture::parse(bytes) {
        Ok(capture) => Some(capture),
        Err(error) => {
            eprintln!("{error}");
            None
        }
    });
    let (evidence, evidence_status) = match (&capture, bytes) {
        (Some(capture), _) => (Evidence::Capture(capture), ReportEvidenceStatus::Available),
        (None, Some(_)) => (Evidence::Invalid, ReportEvidenceStatus::Invalid),
        (None, None) => (Evidence::Missing, ReportEvidenceStatus::Missing),
    };
    let result = judge(&project, evidence);
    let source_digest = report_source_digest(&project.definition_parts().collect::<Vec<_>>())?;
    let mut report = ReportComparison {
        kind: "powerBi".to_owned(),
        source_digest,
        evidence_status,
        captured_at: capture
            .as_ref()
            .map(|record| record.captured_at().to_owned()),
        page_scope: vec![],
        pages: vec![],
        excluded_pages: vec![],
        visuals: vec![],
    };
    let mut captured: BTreeMap<_, _> = capture
        .iter()
        .flat_map(|c| c.pages())
        .map(|p| (p.id(), p))
        .collect();
    let pages: BTreeMap<_, _> = project.pages().map(|p| (p.name.as_deref(), p)).collect();
    let report_unbound = captured.keys().any(|id| !pages.contains_key(&Some(*id)));
    for (saved, judged) in project.pages().zip(result.pages) {
        let id = name(saved.name.as_deref(), &saved.status)?;
        if judged.ambiguous {
            return Err(declaration_error(&saved.status));
        }
        let mut names = BTreeMap::new();
        for visual in saved.visuals.iter() {
            if names
                .insert(name(visual.name.as_deref(), &visual.status)?, visual)
                .is_some()
            {
                return Err(declaration_error(&visual.status));
            }
        }
        let tooltip = saved.kind.as_deref() == Some("Tooltip")
            || saved
                .binding
                .as_ref()
                .is_some_and(|b| b.kind.as_str() == "Tooltip");
        let hidden = tooltip || saved.visibility.as_deref() == Some("HiddenInViewMode");
        report.page_scope.push(scope(id, !hidden));
        if hidden {
            let kind = saved
                .kind
                .as_deref()
                .filter(|kind| !kind.is_empty())
                .unwrap_or(if tooltip { "Tooltip" } else { "page" });
            report
                .excluded_pages
                .push(exclude(id, kind, Excluded::Hidden));
            continue;
        }
        let missing_reason = match (evidence, captured.remove(id)) {
            (Evidence::Missing, _) => Some(ReportMissingReason::NoRecord),
            (Evidence::Invalid, _) => Some(ReportMissingReason::NoUsableEvidence),
            (_, _) if report_unbound => Some(ReportMissingReason::Unbound),
            (_, None) => Some(ReportMissingReason::NoRecord),
            (_, Some(page))
                if page.visuals().iter().any(|v| {
                    names.get(v.id()).is_none_or(|saved| {
                        saved
                            .visual_type
                            .as_deref()
                            .is_some_and(|kind| kind != v.kind())
                    })
                }) =>
            {
                Some(ReportMissingReason::Unbound)
            }
            _ => None,
        };
        let usable = missing_reason.is_none();
        let mut page = ReportPageInput {
            id: id.to_owned(),
            coverage: if usable {
                ReportCoverage::Present
            } else {
                ReportCoverage::Missing
            },
            missing_reason,
            visual_scope: vec![],
            exclusions: vec![],
        };
        for (visual, reason) in judged.excluded {
            let qualified = format!("{id}/{visual}");
            let (kind, reason) = match reason {
                join::Exclusion::Group => ("visualGroup", Excluded::Container),
                join::Exclusion::Hidden | join::Exclusion::NonData => {
                    let saved = names.get(visual.as_str()).ok_or_else(scope_error)?;
                    let kind = saved
                        .visual_type
                        .as_deref()
                        .filter(|kind| !kind.is_empty())
                        .ok_or_else(|| declaration_error(&saved.status))?;
                    (
                        kind,
                        if reason == join::Exclusion::Hidden {
                            Excluded::Hidden
                        } else {
                            Excluded::NonData
                        },
                    )
                }
                join::Exclusion::Tooltip => return Err(scope_error()),
            };
            page.visual_scope.push(scope(&qualified, false));
            page.exclusions.push(exclude(&qualified, kind, reason));
        }
        for visual in judged.visuals {
            let qualified = format!("{id}/{}", visual.id);
            page.visual_scope.push(scope(&qualified, true));
            let measures = project.measures(id, &visual.id).collect();
            report
                .visuals
                .push(card_visual(id, qualified, visual, measures, usable));
        }
        page.visual_scope.sort_unstable_by(|a, b| a.id.cmp(&b.id));
        page.exclusions.sort_unstable_by(|a, b| a.id.cmp(&b.id));
        report.pages.push(page);
    }
    report.page_scope.sort_unstable_by(|a, b| a.id.cmp(&b.id));
    report
        .excluded_pages
        .sort_unstable_by(|a, b| a.id.cmp(&b.id));
    report.pages.sort_unstable_by(|a, b| a.id.cmp(&b.id));
    report.visuals.sort_unstable_by(|a, b| a.id.cmp(&b.id));
    Ok(report)
}

fn name<'a>(value: Option<&'a str>, status: &Disposition) -> Result<&'a str, Error> {
    value
        .filter(|v| !v.is_empty() && !v.contains('/'))
        .ok_or_else(|| declaration_error(status))
}

fn declaration_error(status: &Disposition) -> Error {
    status
        .position
        .document
        .as_ref()
        .map_or_else(scope_error, |path| {
            Error::Step(format!(
                "Power BI project has a declaration the report card cannot represent in '{path}'."
            ))
        })
}

fn scope_error() -> Error {
    Error::Step(
        "Power BI project has a page or visual declaration the report card cannot represent."
            .to_owned(),
    )
}

fn scope(id: &str, in_scope: bool) -> ReportScope {
    ReportScope {
        id: id.to_owned(),
        in_scope,
    }
}

fn exclude(id: &str, kind: &str, reason: Excluded) -> ReportExclusion {
    ReportExclusion {
        id: id.to_owned(),
        kind: kind.to_owned(),
        reason,
    }
}

fn card_visual(
    page: &str,
    id: String,
    visual: VisualResult,
    measure_ids: BTreeSet<String>,
    usable: bool,
) -> ReportVisual {
    let mut outcome = visual.values.outcome;
    let mut reasons = visual.values.reasons;
    if !usable && reasons.iter().any(|r| matches!(r, Reason::Mismatch(_))) {
        outcome = Outcome::ProducedNotCompared;
        reasons = vec![Reason::NoUsableEvidence];
    }
    let matched = outcome == Outcome::ProducedValuesMatched;
    // The independent count measures distinct nonblank groups, not physical detail rows.
    // A v9 match can carry it only when the two denominators agree.
    let independent_count = visual
        .full_count
        .filter(|&count| !matched || Some(count) == visual.capture_detail_rows);
    if matched && usable && visual.capture_detail_rows == Some(0) {
        outcome = Outcome::ProducedNotCompared;
        reasons = vec![Reason::NoCellCompared];
    }
    reasons.sort_unstable();
    reasons.dedup();
    let judged = usable
        && (outcome == Outcome::ProducedValuesMatched
            || reasons.iter().any(|r| matches!(r, Reason::Mismatch(_))));
    let measures: Vec<_> = measure_ids
        .iter()
        .map(|id| {
            let mut measure = ReportMeasure {
                column: id.clone(),
                ..ReportMeasure::default()
            };
            if judged && let Some(stats) = visual.values.measures.get(id) {
                let pairs = &stats.established;
                measure.compared_cells = pairs.compared as u64;
                measure.compared_detail_cells = pairs.detail as u64;
                measure.identical_cells = pairs.identical as u64;
                measure.non_null_cells = pairs.non_null as u64;
                measure.mixed_type_cells = pairs.mixed as u64;
                measure.max_absolute_difference =
                    pairs.largest_difference.filter(|n| n.is_finite());
            }
            measure
        })
        .collect();
    let evidence = (outcome == Outcome::ProducedValuesMatched).then(|| {
        if measures.iter().any(|m| m.non_null_cells > 0) {
            ReportMatchEvidence::Substantive
        } else {
            ReportMatchEvidence::AllNull
        }
    });
    ReportVisual {
        id,
        page_id: page.to_owned(),
        outcome,
        window_check: reasons
            .contains(&Reason::Windowed)
            .then_some(match visual.window {
                WindowCheck::Matched => ReportWindowCheck::Matched,
                WindowCheck::Mismatched => ReportWindowCheck::Mismatched,
                WindowCheck::NotCompared | WindowCheck::NotComparedFor(_) => {
                    ReportWindowCheck::NotCompared
                }
            }),
        refusal_code: visual.refusal,
        reasons,
        evidence,
        capture_rows: visual.capture_detail_rows.map(|n| n as u64),
        candidate_rows: visual.candidate_detail_rows.map(|n| n as u64),
        independent_count: independent_count.map(|n| n as u64),
        measure_ids: measure_ids.into_iter().collect(),
        measures,
    }
}
