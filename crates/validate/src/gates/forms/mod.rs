//! Drive a built form app in fixture mode and compare it with an independent reference.

mod browser;
mod compare;

use std::path::Path;

use rfm_ir::data_app::{DATA_APP_INPUT_VERSION, DataAppInput};
use rfm_ir::form_gates::FormGateReports;
use rfm_ir::reference::{REFERENCE_VERSION, Reference};

use crate::gates::g4::StaticServer;
use crate::oracle::{Browser, LaunchOptions};

/// A failure before any scenario could be driven.
///
/// Match with a fallback outside this crate, even when handling every known variant.
///
/// ```compile_fail,E0004
/// use rfm_validate::gates::forms::FormGateError;
///
/// fn classify(error: FormGateError) {
///     match error {
///         FormGateError::InputVersion
///         | FormGateError::ReferenceVersion { .. }
///         | FormGateError::ReferenceIncomplete
///         | FormGateError::NoBuild
///         | FormGateError::Serve(_)
///         | FormGateError::Browser(_) => (),
///     }
/// }
/// ```
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum FormGateError {
    /// The data app input has an unsupported version.
    #[error("expected data app input version {DATA_APP_INPUT_VERSION}")]
    InputVersion,
    /// The reference has an unsupported version.
    #[error("unsupported reference version {found} (expected {REFERENCE_VERSION})")]
    ReferenceVersion {
        /// The version in the supplied reference.
        found: u32,
    },
    /// The reference is incomplete.
    #[error("the reference is incomplete")]
    ReferenceIncomplete,
    /// The fixture build is missing its entry.
    #[error("the fixture build has no fixture.html")]
    NoBuild,
    /// The fixture build could not be served.
    #[error("cannot serve the fixture build: {0}")]
    Serve(#[from] std::io::Error),
    /// The comparison browser could not be started.
    #[error("cannot launch the comparison browser: {0}")]
    Browser(#[from] crate::oracle::OracleError),
}

/// Check text, bindings and geometry against every scenario of a complete reference.
///
/// `dist` contains the output of the app's fixture build. Each scenario starts in a fresh tab.
/// An individual scenario that cannot render counts as a failure; the rest are still attempted.
///
/// # Errors
///
/// Returns an error if the input or reference version is unsupported, the reference is incomplete,
/// or the fixture build cannot be served and opened.
pub fn check(
    input: &DataAppInput,
    reference: &Reference,
    dist: &Path,
) -> Result<FormGateReports, FormGateError> {
    if input.version != DATA_APP_INPUT_VERSION {
        return Err(FormGateError::InputVersion);
    }
    if reference.version != REFERENCE_VERSION {
        return Err(FormGateError::ReferenceVersion {
            found: reference.version,
        });
    }
    if !reference.complete {
        return Err(FormGateError::ReferenceIncomplete);
    }
    let mut checks = compare::Checks::default();
    let recorded: std::collections::BTreeSet<_> = reference
        .pages
        .iter()
        .filter_map(|page| browser::module(input, &page.page))
        .map(|form| form.id.as_str())
        .collect();
    for form in &input.forms {
        if !recorded.contains(form.id.as_str()) {
            checks.form_not_recorded(form);
        }
    }
    let needs_browser = reference.pages.iter().any(|page| {
        browser::module(input, &page.page).is_some()
            && page
                .scenarios
                .iter()
                .any(|scenario| !scenario.state.contains_key("notJudged"))
    });
    let runner = if needs_browser {
        if !dist.join("fixture.html").is_file() {
            return Err(FormGateError::NoBuild);
        }
        let server = StaticServer::start_with(dist, None)?;
        let browser = Browser::launch(&LaunchOptions::default())?;
        let url = format!("{}/fixture.html", server.origin());
        Some((server, browser, url))
    } else {
        None
    };
    for page in &reference.pages {
        let form = browser::module(input, &page.page);
        for scenario in &page.scenarios {
            checks.rich_text_findings(&page.page, form, scenario);
            if let Some(reason) = scenario.state.get("notJudged") {
                checks.not_read(&page.page, scenario, reason);
                continue;
            }
            let mut supplied_sizes = browser::WindowSizes::new();
            let read = form
                .ok_or_else(|| {
                    browser::ReadError::from("The recorded form is missing from the input")
                })
                .and_then(|form| {
                    let (_, browser, url) = runner.as_ref().ok_or_else(|| {
                        browser::ReadError::from("No browser was opened for the reference")
                    })?;
                    browser::read(
                        browser,
                        url,
                        input,
                        reference,
                        form,
                        scenario,
                        &mut supplied_sizes,
                    )
                });
            checks.scenario(
                input,
                &page.page,
                form,
                scenario,
                read.as_ref(),
                &supplied_sizes,
            );
        }
    }
    Ok(checks.finish())
}

#[cfg(test)]
mod tests {
    use rfm_ir::gates::GateOutcome;
    use rfm_ir::reference::{RectUnit, RefRect};
    use serde_json::json;

    use super::*;

    fn example() -> (DataAppInput, Reference) {
        let input = serde_json::from_str(include_str!(
            "../../../../access/tests/expected/forms_f1.json"
        ))
        .unwrap();
        let reference = serde_json::from_str(include_str!(
            "../../../../testkit/fixtures/access/forms/access.json"
        ))
        .unwrap();
        (input, reference)
    }

    #[test]
    fn a_form_without_a_reference_page_fails_the_layout_gate() {
        let (input, mut reference) = example();
        reference.pages.retain(|page| page.page != "F1");
        for page in &mut reference.pages {
            page.scenarios.clear();
        }
        let report = check(&input, &reference, Path::new(".")).unwrap();
        assert_eq!(report.g4b.counts.fail, 1);
        assert_eq!(report.g4b.checks[0].property, "formNotRecorded");
        assert_eq!(report.g4b.checks[0].at.page, "F1");
    }

    #[test]
    fn a_wrong_reference_version_is_reported_before_incompleteness() {
        let (input, mut reference) = example();
        reference.version = REFERENCE_VERSION + 1;
        reference.complete = false;
        let error = check(&input, &reference, Path::new(".")).unwrap_err();
        assert_eq!(
            error.to_string(),
            format!(
                "unsupported reference version {} (expected {REFERENCE_VERSION})",
                reference.version
            )
        );
    }

    #[test]
    fn an_incomplete_reference_says_what_failed() {
        let (input, mut reference) = example();
        reference.complete = false;
        let error = check(&input, &reference, Path::new(".")).unwrap_err();
        assert_eq!(error.to_string(), "the reference is incomplete");
    }

    #[test]
    fn a_missing_driver_snapshot_fails_all_form_gates_without_a_browser() {
        let (input, reference) = example();
        let page = &reference.pages[0];
        let mut checks = compare::Checks::default();
        checks.scenario(
            &input,
            &page.page,
            browser::module(&input, &page.page),
            &page.scenarios[0],
            browser::missing_probe_read().as_ref(),
            &browser::WindowSizes::new(),
        );
        assert_missing_driver(checks.finish());
    }

    #[test]
    fn a_supplied_window_is_a_layout_condition_not_a_check() {
        let (input, mut reference) = example();
        reference.pages.retain(|page| page.page == "F1");
        let scenario = &mut reference.pages[0].scenarios[0];
        scenario.id = "sized".into();
        scenario.window = Some(RefRect {
            unit: RectUnit::Px,
            left: 11,
            top: 12,
            width: 80,
            height: 40,
        });
        scenario.items.clear();
        scenario.state.clear();
        let page = &reference.pages[0];
        let scenario = &page.scenarios[0];
        let form = browser::module(&input, &page.page).unwrap();
        let supplied = browser::window_sizes(&input, &reference, scenario);
        let mut checks = compare::Checks::default();
        checks.scenario(
            &input,
            &page.page,
            Some(form),
            scenario,
            Err(&browser::ReadError::from("the form did not settle")),
            &supplied,
        );
        let layout = checks.finish().g4b;
        assert!(
            layout
                .checks
                .iter()
                .all(|check| check.property != "insideSize"),
            "the viewport fed to the page must not be judged",
        );
        assert_eq!(
            (
                layout.counts.pass,
                layout.counts.fail,
                layout.counts.not_judged
            ),
            (0, 1, 0)
        );
        assert_eq!(layout.conditions.len(), 1);
        let condition = &layout.conditions[0];
        assert_eq!(condition.at.scenario, scenario.id);
        assert_eq!(condition.form, form.id);
        assert_eq!((condition.width_twips, condition.height_twips), (1200, 600));
    }

    #[test]
    #[ignore = "needs a Chromium-family browser"]
    fn a_probe_without_forms_fails_all_form_gates() {
        let (mut input, mut reference) = example();
        input.forms.retain(|form| form.source.as_str() == "form:F1");
        reference.pages.retain(|page| page.page == "F1");
        reference.pages[0].scenarios.truncate(1);
        let dir = tempfile::tempdir_in(".").unwrap();
        std::fs::write(
            dir.path().join("fixture.html"),
            format!(
                "<!doctype html><script>globalThis.__rfmProbe = {{ snapshot: () => ({{ version: {} }}) }};</script>",
                browser::PROBE_VERSION
            ),
        )
        .unwrap();

        assert_missing_driver(check(&input, &reference, dir.path()).unwrap());
    }

    fn assert_missing_driver(report: FormGateReports) {
        for (counts, checks) in [
            (report.g2.counts, report.g2.checks),
            (report.g4a.counts, report.g4a.checks),
            (report.g4b.counts, report.g4b.checks),
        ] {
            assert_eq!((counts.pass, counts.fail, counts.not_judged), (0, 1, 0));
            assert_eq!(checks[0].property, "render");
            assert_eq!(checks[0].outcome, GateOutcome::Fail);
            assert_eq!(
                checks[0].observed,
                Some(json!({
                    "reason": "missingProbeDriver",
                    "probeDiagnostic": "The app's probe has no forms driver; regenerate the app with the current kit"
                }))
            );
        }
    }
}
