//! The fleet catalog entry of an app (`catalog/<slug>.yaml`, [`rfm_ir::catalog::CatalogEntry`]):
//! where it came from, what made it, what it reads, how it fared at the gates, how much of it is
//! supported, and its structural fingerprints. It holds names only: no secret, no environment
//! identifier, no URL of a deployment. Written by the tool; deterministic for the same inputs.

use std::collections::BTreeMap;

use rfm_ir::catalog::{
    CATALOG_VERSION, CalcFingerprint, CatalogData, CatalogEntry, CatalogGate, CatalogSource,
    Fingerprints, GateRef, Generation, LibraryIdentity, LifecycleState, PatternFingerprint,
    Support, Verdict, WorksheetFingerprint,
};
use rfm_ir::gates::{GateOutcome, RunResult, RunScorecard, ToolIdentity};

use crate::fingerprint::{self, Prints};

/// The app's entry at a commit of the fleet checkout at `root` (`catalog/<slug>.yaml`), when it
/// has one.
///
/// # Errors
///
/// When git fails or the file is not an entry.
pub fn on_commit(
    root: &std::path::Path,
    commit: &str,
    slug: &str,
) -> Result<Option<CatalogEntry>, String> {
    let path = format!("catalog/{slug}.yaml");
    let bytes = crate::git::Git::new(root)
        .show(commit, &path)
        .map_err(|e| e.to_string())?;
    bytes
        .map(|bytes| {
            rfm_ir::catalog::parse_entry(&String::from_utf8_lossy(&bytes))
                .map(rfm_ir::catalog::StoredEntry::into_entry)
                .map_err(|e| format!("{path}: {e}"))
        })
        .transpose()
}

/// The entry of a generated app, before landing sets its baseline. `content_sha256` is the
/// workbook's content digest (`rfm_tableau::content_sha256`).
///
/// The state is `validated` when the run passed (every gate that ran passed and every step
/// completed) or passed with accepted deviations (with that verdict), else `generated`, with the
/// verdict `notPassing`: a failing app may land, as a draft pull request for repair, and its
/// entry says so.
///
/// A pass is then settled against the gates every entry must have evaluated, and those the app's
/// entry on `main` (`previous`) evaluated ([`CatalogEntry::settle`]): a run that left one of them
/// unevaluated fails, and its entry is `notFullyEvaluated`. Landing settles it again against the
/// entry on the checkout's `main`, and [`conclude`] brings it to the run's final scorecard.
///
/// `composites` names, by worksheet, the library composite that draws it (`ValueCard`), from
/// the app's source map: the scorecard's `component` is the app's own sheet component.
pub fn entry(
    scorecard: &RunScorecard,
    content_sha256: &str,
    library: Option<LibraryIdentity>,
    prints: &Prints,
    composites: &BTreeMap<&str, &str>,
    previous: Option<&CatalogEntry>,
) -> CatalogEntry {
    let app = scorecard.app.as_ref();
    let worksheets = &scorecard.worksheets;
    let count = |f: &dyn Fn(&rfm_ir::gates::WorksheetScore) -> bool| {
        worksheets.iter().filter(|w| f(w)).count()
    };
    let verdict = verdict(scorecard, previous);
    let mut entry = CatalogEntry {
        version: CATALOG_VERSION,
        upgraded: None,
        slug: app.map(|a| a.package.clone()).unwrap_or_default(),
        title: app.map(|a| a.title.clone()).unwrap_or_default(),
        state: if matches!(verdict, Verdict::Pass | Verdict::PassWithAcceptedDeviations) {
            LifecycleState::Validated
        } else {
            LifecycleState::Generated
        },
        verdict,
        source: CatalogSource {
            workbook: scorecard.source.file().to_owned(),
            content_sha256: Some(content_sha256.to_owned()),
            file_sha256: None,
            view: scorecard
                .source
                .workbook()
                .map(|w| w.view_url.clone())
                .filter(|v| !v.is_empty()),
        },
        generation: Generation {
            tool: scorecard.tool.clone(),
            library,
            baseline: None,
            merge: None,
        },
        data: app.map(|a| CatalogData {
            model: a.model.clone(),
            lakehouse: a.lakehouse.clone(),
        }),
        gates: scorecard
            .gates
            .iter()
            .map(|g| CatalogGate {
                gate: g.gate,
                mode: g.mode,
                outcome: g.outcome.into(),
            })
            .collect(),
        not_evaluated: Vec::new(),
        support: Some(Support {
            worksheets: worksheets.len(),
            planned: count(&|w| w.planned),
            with_query: count(&|w| w.dax),
            drawn: count(&|w| w.layer.as_deref().is_some_and(|l| l != "placeholder")),
            dashboards: scorecard.dashboards.len(),
            layers: app.map(|a| a.layers.clone()).unwrap_or_default(),
            placeholders: scorecard.placeholders.clone(),
            ready: None,
            blockers: BTreeMap::new(),
        }),
        fingerprints: fingerprints(prints, composites),
    };
    left_unevaluated(&mut entry, scorecard);
    entry.settle(previous);
    entry
}

/// Lists in an entry whose verdict is a pass, or not fully evaluated, the gates the run left
/// unevaluated for want of an input the user can give ([`RunScorecard::unevaluated`]), before
/// [`CatalogEntry::settle`] adds the required ones it lacks; a pass with such gates becomes
/// `notFullyEvaluated`. The entry's format is unchanged: they are gates in `notEvaluated`.
fn left_unevaluated(entry: &mut CatalogEntry, scorecard: &RunScorecard) {
    if !matches!(
        entry.verdict,
        Verdict::Pass | Verdict::PassWithAcceptedDeviations | Verdict::NotFullyEvaluated
    ) {
        return;
    }
    for u in &scorecard.unevaluated {
        let gate = GateRef {
            gate: u.gate,
            mode: u.mode,
        };
        if !entry.not_evaluated.contains(&gate) {
            entry.not_evaluated.push(gate);
        }
    }
    if !entry.not_evaluated.is_empty() {
        entry.verdict = Verdict::NotFullyEvaluated;
    }
}

/// The verdict of a run's scorecard, before [`CatalogEntry::settle`] lists the gates a pass
/// lacks. A run fails when nothing but required gates were left unevaluated
/// ([`not_evaluated_failures`]); the entry of that run is a pass that `settle` makes
/// `notFullyEvaluated`, so that the run fails exactly when the entry is not a pass.
fn verdict(scorecard: &RunScorecard, previous: Option<&CatalogEntry>) -> Verdict {
    let ran = scorecard.gates.iter().any(|g| g.outcome.is_some());
    let gaps = not_evaluated_failures(scorecard, previous);
    let only_gaps = !scorecard.failures.is_empty() && scorecard.failures == gaps;
    match scorecard.result {
        RunResult::Passed => Verdict::Pass,
        RunResult::PassedWithAcceptedDeviations => Verdict::PassWithAcceptedDeviations,
        RunResult::PassedNotFullyEvaluated => Verdict::NotFullyEvaluated,
        RunResult::NotFullyCompared => Verdict::NotPassing,
        RunResult::Failed if only_gaps && scorecard.failed_checks.is_empty() => Verdict::Pass,
        RunResult::Failed if only_gaps => Verdict::PassWithAcceptedDeviations,
        RunResult::Failed if ran || !scorecard.failures.is_empty() => Verdict::NotPassing,
        RunResult::Failed => Verdict::NotRun,
    }
}

/// The gates a pass requires that the scorecard did not evaluate (neither passed nor failed),
/// `previous` being the app's entry on the fleet's `main`
/// ([`rfm_ir::catalog::not_evaluated`]), each as the failure the run reports.
pub fn not_evaluated_failures(
    scorecard: &RunScorecard,
    previous: Option<&CatalogEntry>,
) -> Vec<String> {
    let evaluated: Vec<GateRef> = scorecard
        .gates
        .iter()
        .filter(|g| matches!(g.outcome, Some(GateOutcome::Pass | GateOutcome::Fail)))
        .map(|g| GateRef {
            gate: g.gate,
            mode: g.mode,
        })
        .collect();
    rfm_ir::catalog::not_evaluated(&evaluated, previous)
        .iter()
        .map(|gate| {
            format!(
                "{} was not evaluated: a pass requires it (the catalog entry says \
                 `notFullyEvaluated`)",
                gate.label()
            )
        })
        .collect()
}

/// Brings an entry made before the run ended (landing writes it before the fleet's checks and
/// the commit) to the run's final scorecard: the verdict is the final card's, settled against
/// `previous` as at first, and a verdict that is no longer a pass takes `validated` back to
/// `generated`. A state set outside the tool is kept.
pub fn conclude(
    entry: &mut CatalogEntry,
    scorecard: &RunScorecard,
    previous: Option<&CatalogEntry>,
) {
    entry.verdict = verdict(scorecard, previous);
    entry.not_evaluated.clear();
    left_unevaluated(entry, scorecard);
    entry.settle(previous);
    let pass = matches!(
        entry.verdict,
        Verdict::Pass | Verdict::PassWithAcceptedDeviations
    );
    if !pass && entry.state == LifecycleState::Validated {
        entry.state = LifecycleState::Generated;
    }
}

/// The entry of a workbook that was read and fingerprinted, without generating an app.
pub fn profiled(
    slug: &str,
    title: &str,
    workbook: &str,
    content_sha256: &str,
    tool: ToolIdentity,
    prints: &Prints,
) -> CatalogEntry {
    CatalogEntry {
        version: CATALOG_VERSION,
        upgraded: None,
        slug: slug.to_owned(),
        title: title.to_owned(),
        state: LifecycleState::Profiled,
        verdict: Verdict::NotRun,
        source: CatalogSource {
            workbook: workbook.to_owned(),
            content_sha256: Some(content_sha256.to_owned()),
            file_sha256: None,
            view: None,
        },
        generation: Generation {
            tool,
            library: None,
            baseline: None,
            merge: None,
        },
        data: None,
        gates: Vec::new(),
        not_evaluated: Vec::new(),
        support: None,
        fingerprints: fingerprints(prints, &BTreeMap::new()),
    }
}

/// The fingerprints group of an entry; `composites` names the library composite that draws a
/// worksheet, by worksheet name.
pub fn fingerprints(prints: &Prints, composites: &BTreeMap<&str, &str>) -> Fingerprints {
    Fingerprints {
        scheme: fingerprint::SCHEME,
        vocabulary: fingerprint::VOCABULARY,
        worksheets: prints
            .sheets
            .iter()
            .map(|s| WorksheetFingerprint {
                worksheet: s.worksheet.clone(),
                structural: s.structural_hash.clone(),
                structural_text: s.structural.clone(),
                coarse: s.coarse_hash.clone(),
                coarse_text: s.coarse.clone(),
                component: composites
                    .get(s.worksheet.as_str())
                    .map(|c| (*c).to_owned()),
            })
            .collect(),
        calcs: prints
            .calcs
            .iter()
            .map(|c| CalcFingerprint {
                calc: c.calc.clone(),
                template: c.hash.clone(),
                template_text: c.template.clone(),
            })
            .collect(),
        patterns: prints
            .patterns
            .iter()
            .map(|p| PatternFingerprint {
                kind: p.kind,
                item: p.item.clone(),
                fingerprint: p.hash.clone(),
                text: p.text.clone(),
            })
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fingerprint::SheetPrint;

    #[test]
    fn a_worksheet_names_the_library_composite_that_draws_it() {
        let card: RunScorecard = serde_json::from_value(serde_json::json!({
            "version": 1,
            "tool": { "version": "0.0.0", "commit": "c" },
            "workbook": { "file": "w.twbx", "sha256": "s", "viewUrl": "" },
            "passed": false,
            "result": "failed",
            "tokens": 0,
            "gates": [],
            "dashboards": [],
            "worksheets": [
                { "worksheet": "Card", "planned": true, "component": "CardSheet",
                  "layer": "composite", "dax": true },
                { "worksheet": "Bars", "planned": true, "component": "Bars",
                  "layer": "grammar", "dax": true }
            ],
            "steps": [],
            "placeholders": {},
            "diagnostics": {},
            "artifacts": {}
        }))
        .unwrap();
        let sheet = |name: &str| SheetPrint {
            worksheet: name.to_owned(),
            structural: String::new(),
            structural_hash: String::new(),
            coarse: String::new(),
            coarse_hash: String::new(),
        };
        let prints = Prints {
            sheets: vec![sheet("Card"), sheet("Bars")],
            ..Prints::default()
        };
        let composites = BTreeMap::from([("Card", "ValueCard")]);
        let entry = entry(&card, "digest", None, &prints, &composites, None);
        let drawn: Vec<_> = entry
            .fingerprints
            .worksheets
            .iter()
            .map(|w| (w.worksheet.as_str(), w.component.as_deref()))
            .collect();
        assert_eq!(drawn, [("Card", Some("ValueCard")), ("Bars", None)]);
    }
}
