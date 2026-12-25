use jiff::Timestamp;
use serde::Deserialize;

use super::{
    ComparisonProject, Error, Evidence, ReportComparison, ReportInput, compare_opened, join,
    report_source_digest,
};
use crate::power_bi::at_entry;
use crate::power_bi::bracket::diagnostics::Hold;

const PILOT: &str = "de5f9faa9e1158f4d0251ae1fc4e65a8aedb81e2c65472263122fac49df8f5f1";
#[cfg(test)]
const DISTINCT: &str = "827bdd855d9e5bc5cc176137e71da357683671a4ba1a65ced168cbc4b6d734e7";
#[cfg(test)]
const RESERVED_GROUP: &str = "148a461dedbd0555e75d63b0fbdae0af96a1be75aedd5f95b347f61c288a0a8c";

fn admitted(project: &ComparisonProject) -> bool {
    let parts: Vec<_> = project.definition_parts().collect();
    parts.len() == 13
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
        })
}

pub(in crate::power_bi) struct CheckedInput<'a> {
    project: &'a ComparisonProject,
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

pub(in crate::power_bi) fn compare_ready(
    input: &ReportInput<'_>,
    bytes: Option<&[u8]>,
    judge: impl FnOnce(CheckedInput<'_>) -> join::ReportComparison,
) -> Result<ReportComparison, Error> {
    let project = at_entry(input.file, ComparisonProject::open)
        .ok()
        .and_then(Result::ok)
        .filter(admitted)
        .ok_or_else(|| Error::Step(Hold::Unsupported.line().into()))?;
    compare_admitted(project, bytes, judge)
}

#[cfg(test)]
pub(in crate::power_bi) fn compare_model_fixture(
    project: ComparisonProject,
    bytes: Option<&[u8]>,
    judge: impl FnOnce(CheckedInput<'_>) -> join::ReportComparison,
) -> Result<ReportComparison, Error> {
    compare_admitted(project, bytes, judge)
}

fn compare_admitted(
    project: ComparisonProject,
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
