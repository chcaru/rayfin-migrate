use std::{process::ExitCode, sync::Arc};

use jiff::Timestamp;
use rfm_fabric::{
    AccessToken, Audience, FabricClient, HttpClient, PowerBiClient, TokenProvider,
    attestation::Target, http::ReadSession,
};
use rfm_powerbi::comparison::{Candidate, compare_visual};
use rfm_powerbi::revision::DefinitionEntry;
use serde::Deserialize;

use super::{
    Args, Capture, ComparisonProject, Error, Evidence, Offline, Reason, ReportCapture,
    ReportComparison, ReportInput, SourceRun, ToolIdentity, compare_opened, join,
    report_source_digest,
};
use crate::power_bi::at_entry;
use crate::power_bi::bracket::{
    Service,
    diagnostics::{Hold, Notes},
    rule,
};

const PILOT: &str = "de5f9faa9e1158f4d0251ae1fc4e65a8aedb81e2c65472263122fac49df8f5f1";
const REVENUE_OPPORTUNITIES: &str =
    "ffddf54fb1b34c051d5fea28f34d5aa0cb4aecaa0b3e7943bd711ea66cada500";
#[cfg(test)]
const DISTINCT: &str = "827bdd855d9e5bc5cc176137e71da357683671a4ba1a65ced168cbc4b6d734e7";
#[cfg(test)]
const RESERVED_GROUP: &str = "148a461dedbd0555e75d63b0fbdae0af96a1be75aedd5f95b347f61c288a0a8c";

fn admitted(project: &ComparisonProject) -> Option<&'static DefinitionEntry> {
    let parts: Vec<_> = project.definition_parts().collect();
    if report_source_digest(&parts).is_ok_and(|digest| digest == REVENUE_OPPORTUNITIES) {
        return Some(&DefinitionEntry::REVENUE_OPPORTUNITIES);
    }
    let pinned = parts.len() == 13
        && report_source_digest(&parts).is_ok_and(|digest| {
            digest == PILOT || {
                #[cfg(test)]
                {
                    digest == DISTINCT || digest == RESERVED_GROUP
                }
                #[cfg(not(test))]
                {
                    false
                }
            }
        });
    pinned.then_some(&DefinitionEntry::INVENTED)
}

struct SessionOnly;

impl TokenProvider for SessionOnly {
    fn token(&self, audience: Audience) -> Result<AccessToken, rfm_fabric::Error> {
        Err(rfm_fabric::Error::Token {
            audience: audience.resource().into(),
            message: "only bounded session reads can obtain a token".into(),
        })
    }
}

pub(in crate::power_bi) fn run_live(args: &Args, target: &Target) -> anyhow::Result<ExitCode> {
    dispatch_live(args, |input, capture| {
        let http = HttpClient::new(Arc::new(SessionOnly));
        let service = Service {
            fabric: &FabricClient::new(http.clone()),
            pbi: &PowerBiClient::new(http),
            target,
            session: &ReadSession::start(),
            #[cfg(test)]
            checkpoint: &|_| {},
            #[cfg(test)]
            extra_reply: false,
        };
        compare_for_live(input, capture, &service, |line| eprintln!("{line}"))
    })
}

pub(in crate::power_bi) fn dispatch_live(
    args: &Args,
    compare: impl FnOnce(&ReportInput<'_>, Option<&[u8]>) -> Result<ReportComparison, Error>,
) -> anyhow::Result<ExitCode> {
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
        compare,
        &rule::manifest(),
    )
}

pub(in crate::power_bi) struct CheckedInput<'a> {
    project: &'a ComparisonProject,
    pub(in crate::power_bi) entry: &'static DefinitionEntry,
    evidence: Evidence<'a>,
    observed: Option<Timestamp>,
}

impl<'a> CheckedInput<'a> {
    pub(in crate::power_bi) fn parts(
        &self,
    ) -> (&'a ComparisonProject, Evidence<'a>, Option<Timestamp>) {
        (self.project, self.evidence, self.observed)
    }
}

pub(in crate::power_bi) fn compare_for_live(
    input: &ReportInput<'_>,
    bytes: Option<&[u8]>,
    service: &Service<'_>,
    mut emit: impl FnMut(&str),
) -> Result<ReportComparison, Error> {
    compare_ready(input, bytes, |ready| {
        let Some(held) = hold_capture(&ready) else {
            return service.compare_logged(ready, emit).0;
        };
        let notes = Notes::default();
        notes.keep(Hold::CaptureUnusable);
        notes.lines(&service.session.counts(), &mut emit);
        held
    })
}

fn hold_capture(ready: &CheckedInput<'_>) -> Option<join::ReportComparison> {
    let (project, evidence, observed) = ready.parts();
    let (reason, unowned) = match evidence {
        Evidence::Invalid => (Reason::CaptureFailed, None),
        Evidence::Capture(capture) if capture.is_fixture() => (Reason::RevisionMismatch, None),
        Evidence::Capture(capture) if observed.is_none() => (Reason::CaptureFailed, Some(capture)),
        _ => return None,
    };
    let mut report = project.compare_offline(evidence, &mut Offline);
    for page in &mut report.pages {
        for visual in &mut page.visuals {
            if visual.values.reasons == [Reason::QueryNotRun] {
                visual.values.reasons[0] = unowned.map_or(reason, |capture| {
                    unavailable_visual(capture, &page.id, &visual.id).unwrap_or(Reason::NoRecord)
                });
            }
        }
    }
    Some(report)
}

fn unavailable_visual(capture: &Capture, page: &str, visual: &str) -> Option<Reason> {
    let page = capture.pages().iter().find(|p| p.id() == page)?;
    let visual = page.visuals().iter().find(|v| v.id() == visual)?;
    compare_visual(Some(visual), Candidate::Held(Reason::CaptureFailed))
        .reasons
        .into_iter()
        .next()
}

pub(in crate::power_bi) fn compare_ready(
    input: &ReportInput<'_>,
    bytes: Option<&[u8]>,
    judge: impl FnOnce(CheckedInput<'_>) -> join::ReportComparison,
) -> Result<ReportComparison, Error> {
    let (project, entry) = at_entry(input.file, ComparisonProject::open)
        .ok()
        .and_then(Result::ok)
        .and_then(|project| admitted(&project).map(|entry| (project, entry)))
        .ok_or_else(|| Error::Step(Hold::Unsupported.line().into()))?;
    compare_admitted(project, entry, bytes, judge)
}

#[cfg(test)]
pub(in crate::power_bi) fn compare_model_fixture(
    project: ComparisonProject,
    bytes: Option<&[u8]>,
    judge: impl FnOnce(CheckedInput<'_>) -> join::ReportComparison,
) -> Result<ReportComparison, Error> {
    compare_admitted(project, &DefinitionEntry::INVENTED, bytes, judge)
}

fn compare_admitted(
    project: ComparisonProject,
    entry: &'static DefinitionEntry,
    bytes: Option<&[u8]>,
    judge: impl FnOnce(CheckedInput<'_>) -> join::ReportComparison,
) -> Result<ReportComparison, Error> {
    // Each pin covers the complete opened definition, including the names the mapper checks.
    // Construct the witness only inside that mapper's parse, from the very same immutable input.
    compare_opened(Ok(project), bytes, |project, evidence| {
        let observed = match evidence {
            Evidence::Capture(capture) if !capture.is_fixture() => bytes.and_then(earliest),
            _ => None,
        };
        judge(CheckedInput {
            project,
            entry,
            evidence,
            observed,
        })
    })
}

fn earliest(bytes: &[u8]) -> Option<Timestamp> {
    #[derive(Deserialize)]
    struct Record {
        pages: Vec<Page>,
    }
    #[derive(Deserialize)]
    struct Page {
        visuals: Vec<Visual>,
    }
    #[derive(Deserialize)]
    struct Visual {
        provenance: Provenance,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Provenance {
        binding: String,
        observed_at: Option<String>,
    }

    let record: Record = serde_json::from_slice(bytes).ok()?;
    let mut earliest = None;
    for visual in record.pages.into_iter().flat_map(|p| p.visuals) {
        let p = visual.provenance;
        if p.binding == "exactOwner" {
            let observed: Timestamp = p.observed_at?.parse().ok()?;
            earliest = Some(earliest.map_or(observed, |prior: Timestamp| prior.min(observed)));
        }
    }
    earliest
}
