//! What [`super::list`] reads: a run's output directory (its scorecard names its reports and its
//! app), or an assembled app (`assemble --out`: `apps/<package>/` with its reports under
//! `runs/<package>/reports/`, fixture mode only).

use std::path::{Path, PathBuf};

use rfm_ir::app::AppInput;
use rfm_ir::gates::{
    DataMode, FailedCheck, G2Report, G4aReport, G4bReport, G4cReport, G6Report, GateOutcome,
    ModuleConformanceReport, RunScorecard, Unevaluated, WorksheetScore,
};
use rfm_ir::plan::PhysicalDesign;
use serde::{Deserialize, Serialize};

use crate::score::{self, Results};
use crate::{Error, util};

/// The app's source map, as far as the hand-off reads it (`migration/source-map.json`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceMap {
    /// Every file of the app.
    #[serde(default)]
    pub files: Vec<SourceFile>,
}

/// One file of the source map.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceFile {
    /// Its path relative to the app, with `/` separators.
    pub path: String,
    /// Who owns it: `template`, `derived`, `emitted`, `data` or `library`.
    pub kind: String,
    /// The workbook's nodes it carries (`ws:…`, `db:…`, `zone:…`, `control:…`).
    #[serde(default)]
    pub nodes: Vec<String>,
}

/// What was read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Source {
    /// A run's output directory, with its scorecard.
    Run,
    /// An assembled app, with its fixture reports and no scorecard.
    App,
}

/// A run's or an assembled app's reports, read once.
#[derive(Debug, Clone)]
pub struct Inputs {
    /// What was read.
    pub source: Source,
    /// The app's package name.
    pub package: String,
    /// Where the reports' relative paths start: the run's output directory, or the assembled
    /// app's `runs/<package>/`.
    pub dir: PathBuf,
    /// The app's directory, when the run generated one.
    pub app_dir: Option<PathBuf>,
    /// The build of the tool that made the run, as its scorecard names it (version and commit).
    pub tool: Option<String>,
    /// The SHA-256 of the workbook file the run read, when the scorecard names it.
    pub workbook_sha256: Option<String>,
    /// The SHA-256 of the oracle capture the run read, when it read one.
    pub capture_sha256: Option<String>,
    /// The SHA-256 of Tableau's rendered view the run read, when it read one.
    pub evidence_sha256: Option<String>,
    /// The semantic model the app queries, by name, when the data path deployed one.
    pub model: Option<String>,
    /// The data plan (`data/scenarios/<id>/plan.json`), when the data path wrote one.
    pub plan: Option<PathBuf>,
    /// The semantic model's physical design (`data/design.json`), when the data path ran.
    pub design: Vec<PhysicalDesign>,
    /// The assembly input.
    pub input: Option<AppInput>,
    /// The app's source map.
    pub map: SourceMap,
    /// G4b by data mode.
    pub g4b: Vec<(DataMode, G4bReport)>,
    /// G4c by data mode.
    pub g4c: Vec<(DataMode, G4cReport)>,
    /// Every failed check, as the scorecard names it.
    pub failed: Vec<FailedCheck>,
    /// The gates left unevaluated for want of an input.
    pub unevaluated: Vec<Unevaluated>,
    /// The scorecard's worksheets (empty for an assembled app).
    pub worksheets: Vec<WorksheetScore>,
    /// Each filter control the domain gate did not judge, as the data path recorded it; `None`
    /// when the run wrote no data scorecard (or an unreadable one), so that only the scorecard's
    /// counts by cause are known.
    pub controls: Option<Vec<ControlRecord>>,
}

/// A filter control the domain gate did not judge (neither passed nor failed), as the data
/// path's scorecard records it in the default scenario (`data.scorecard`). A control the run's
/// scorecard counts as passed or failed is left out: the run may judge a control again on the
/// rendered view's pages after the data path wrote its scorecard.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ControlRecord {
    /// The worksheet.
    pub worksheet: String,
    /// The filtered field's id in the capture.
    pub field: String,
    /// Why it was not judged, one of [`crate::data::DOMAIN_CAUSES`].
    pub cause: String,
    /// The error, when its query or comparison could not run.
    pub error: Option<String>,
}

/// The data path's scorecard, as far as [`ControlRecord`] reads it.
#[derive(Deserialize)]
struct DataScorecard {
    #[serde(default)]
    scenarios: Vec<DataScenario>,
}

#[derive(Deserialize)]
struct DataScenario {
    scenario: String,
    #[serde(default)]
    worksheets: Vec<DataSheet>,
}

#[derive(Deserialize)]
struct DataSheet {
    name: String,
    #[serde(default)]
    domains: Vec<DataDomain>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DataDomain {
    field: String,
    #[serde(default)]
    form: Option<serde_json::Value>,
    #[serde(default)]
    blockers: Vec<String>,
    #[serde(default)]
    outcome: Option<GateOutcome>,
    #[serde(default)]
    not_evaluable: Option<String>,
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    uncaptured: bool,
}

/// The controls of `data` the run's `worksheets` do not count as judged ([`ControlRecord`]).
fn controls(data: &DataScorecard, worksheets: &[WorksheetScore]) -> Vec<ControlRecord> {
    let judged = |sheet: &str, field: &str| {
        worksheets
            .iter()
            .find(|w| w.worksheet == sheet)
            .and_then(|w| w.domains.as_ref())
            .is_some_and(|d| {
                d.passed.iter().any(|p| p == field)
                    || d.failures
                        .iter()
                        .any(|f| f.strip_prefix(field).is_some_and(|r| r.starts_with(": ")))
            })
    };
    let Some(scenario) = data
        .scenarios
        .iter()
        .find(|s| s.scenario == rfm_pipeline::run::DEFAULT_SCENARIO)
    else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for sheet in &scenario.worksheets {
        for d in &sheet.domains {
            let cause = crate::data::domain_cause(
                d.not_evaluable.as_deref(),
                d.uncaptured,
                d.outcome,
                !d.blockers.is_empty() || d.form.is_none(),
            );
            let Some(cause) = cause else { continue };
            if judged(&sheet.name, &d.field) {
                continue;
            }
            out.push(ControlRecord {
                worksheet: sheet.name.clone(),
                field: d.field.clone(),
                cause,
                error: d.error.clone().filter(|_| !d.uncaptured),
            });
        }
    }
    out
}

/// Reads `dir`: a run's output directory, an assembled fleet root holding one app, or an app's
/// directory in either.
///
/// # Errors
///
/// [`Error::Usage`] when `dir` is none of these, a fleet root holding several apps, or a run
/// that did not finish ([`crate::unfinished`]) or whose scorecard or a report it names cannot be
/// read: nothing is read from such a run; [`Error::Io`] or [`Error::Json`] when an assembled
/// app's input cannot be read.
pub fn locate(dir: &Path) -> Result<Inputs, Error> {
    if let Some(why) = crate::unfinished(dir) {
        return Err(Error::Usage(why));
    }
    if dir.join("scorecard.json").is_file() {
        return run(dir);
    }
    if dir.join("migration/source-map.json").is_file() {
        let package = util::file_name(dir);
        let mut up = dir.parent();
        while let Some(at) = up {
            if at.join("runs").join(&package).is_dir() {
                return assembled(at, &package);
            }
            if at.join("scorecard.json").is_file() || crate::unfinished(at).is_some() {
                return run(at);
            }
            up = at.parent();
        }
    }
    if dir.join("runs").is_dir() && dir.join("apps").is_dir() {
        let mut packages: Vec<String> = std::fs::read_dir(dir.join("runs"))
            .map_err(Error::io("read", &dir.join("runs")))?
            .filter_map(Result::ok)
            .filter(|e| e.path().join("app-input.json").is_file())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        packages.sort();
        return match packages.as_slice() {
            [one] => assembled(dir, one),
            [] => Err(Error::Usage(format!(
                "{} holds no assembled app (no runs/<package>/app-input.json)",
                dir.display()
            ))),
            many => Err(Error::Usage(format!(
                "{} holds {} apps ({}): give one app's directory, apps/<package>",
                dir.display(),
                many.len(),
                many.join(", ")
            ))),
        };
    }
    Err(Error::Usage(format!(
        "{} is neither a run's output directory (with scorecard.json) nor an assembled app \
         (apps/<package>/ beside runs/<package>/)",
        dir.display()
    )))
}

fn run(dir: &Path) -> Result<Inputs, Error> {
    if let Some(why) = crate::unfinished(dir) {
        return Err(Error::Usage(why));
    }
    let card: RunScorecard = util::read_json(&dir.join("scorecard.json")).map_err(|e| {
        Error::Usage(format!(
            "this run did not finish, or its directory was changed since: its scorecard cannot \
             be read ({e}); run it again"
        ))
    })?;
    let workbook = card
        .source
        .workbook()
        .ok_or_else(|| Error::Usage("repair of a report comparison is not supported".to_owned()))?;
    let artifact = |name: &str| card.artifacts.get(name).map(|p| util::join(dir, p));
    let app_dir = artifact("app").filter(|p| p.is_dir());
    let input: Option<AppInput> = named(dir, &card, "input")?;
    if let Some(input) = &input {
        input.check_pages()?;
    }
    let package = card
        .app
        .as_ref()
        .map(|a| a.package.clone())
        .or_else(|| input.as_ref().map(|i| i.app.package.clone()))
        .or_else(|| app_dir.as_deref().map(util::file_name))
        .unwrap_or_else(|| workbook.file.clone());
    let mut g4b = Vec::new();
    let mut g4c = Vec::new();
    for mode in [DataMode::Fixture, DataMode::Live] {
        let m = score::variant(&mode);
        if let Some(r) = named(dir, &card, &format!("reports.g4b.{m}"))? {
            g4b.push((mode, r));
        }
        if let Some(r) = named(dir, &card, &format!("reports.g4c.{m}"))? {
            g4c.push((mode, r));
        }
    }
    let design = named(dir, &card, "data.design")?.unwrap_or_default();
    let plan = artifact("data.plan");
    if plan.as_ref().is_some_and(|p| !p.is_file()) {
        return Err(Error::Usage(
            "this run's directory was changed since the run finished, or another run was cut \
             off in it: its report `data.plan` is missing; run it again"
                .to_owned(),
        ));
    }
    let controls = named::<DataScorecard>(dir, &card, "data.scorecard")?
        .map(|data| controls(&data, &card.worksheets));
    Ok(Inputs {
        source: Source::Run,
        package,
        map: source_map(app_dir.as_deref()),
        dir: dir.to_path_buf(),
        app_dir,
        tool: Some(format!("{} ({})", card.tool.version, card.tool.commit)),
        workbook_sha256: Some(workbook.sha256.clone()).filter(|s| !s.is_empty()),
        capture_sha256: workbook.capture_sha256.clone(),
        evidence_sha256: workbook.evidence_sha256.clone(),
        model: card.app.as_ref().map(|a| a.model.clone()),
        plan,
        design,
        input,
        g4b,
        g4c,
        failed: card.failed_checks,
        unevaluated: card.unevaluated,
        worksheets: card.worksheets,
        controls,
    })
}

fn assembled(root: &Path, package: &str) -> Result<Inputs, Error> {
    let run = root.join("runs").join(package);
    let reports = run.join("reports");
    let input: AppInput = util::read_json(&run.join("app-input.json"))?;
    input.check_pages()?;
    let g4a: Option<G4aReport> = optional(&reports.join("g4a.json"));
    let g4b: Option<G4bReport> = optional(&reports.join("g4b.json"));
    let g4c: Option<G4cReport> = optional(&reports.join("g4c.json"));
    let results = Results {
        g2: optional::<G2Report>(&reports.join("g2.json")),
        g6: optional::<G6Report>(&reports.join("g6.json")),
        modules: optional::<ModuleConformanceReport>(&reports.join("modules.json")),
        fixture: g4a.zip(g4b.clone()),
        fixture_g4c: g4c.clone(),
        input: Some(input.clone()),
        ..Results::default()
    };
    let app_dir = root.join("apps").join(package);
    Ok(Inputs {
        source: Source::App,
        package: package.to_owned(),
        map: source_map(Some(&app_dir)),
        dir: run.clone(),
        app_dir: Some(app_dir).filter(|p| p.is_dir()),
        tool: None,
        workbook_sha256: None,
        capture_sha256: None,
        evidence_sha256: None,
        model: None,
        plan: None,
        design: Vec::new(),
        input: Some(input),
        g4b: g4b
            .map(|r| vec![(DataMode::Fixture, r)])
            .unwrap_or_default(),
        g4c: g4c
            .map(|r| vec![(DataMode::Fixture, r)])
            .unwrap_or_default(),
        failed: score::failed_checks(&results),
        unevaluated: Vec::new(),
        worksheets: Vec::new(),
        controls: None,
    })
}

/// A report the run's scorecard names, `None` when it names none. The run wrote it whole before
/// it finished, so one that is missing or unreadable now was changed since (or half rewritten by
/// a run cut off in the same directory), and nothing is read from the run.
fn named<T: serde::de::DeserializeOwned>(
    dir: &Path,
    card: &RunScorecard,
    name: &str,
) -> Result<Option<T>, Error> {
    let Some(path) = card.artifacts.get(name).map(|p| util::join(dir, p)) else {
        return Ok(None);
    };
    util::read_json(&path).map(Some).map_err(|e| {
        Error::Usage(format!(
            "this run's directory was changed since the run finished, or another run was cut \
             off in it: its report `{name}` cannot be read ({e}); run it again"
        ))
    })
}

/// A report a step may not have written: absent or unreadable, it adds nothing.
fn optional<T: serde::de::DeserializeOwned>(path: &Path) -> Option<T> {
    path.is_file().then(|| util::read_json(path).ok()).flatten()
}

fn source_map(app: Option<&Path>) -> SourceMap {
    app.and_then(|app| optional(&app.join("migration/source-map.json")))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn planless_page_shape_is_refused_when_read_from_disk() {
        let dir = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
        let run = dir.path().join("runs/test");
        std::fs::create_dir_all(&run).unwrap();
        let mut input: AppInput = serde_json::from_str(include_str!(
            "../../../assemble/tests/golden/app-input.json"
        ))
        .unwrap();
        let invalid = &mut input.dashboards[0];
        invalid.plan = None;
        let name = invalid.name.clone();
        std::fs::write(
            run.join("app-input.json"),
            serde_json::to_vec(&input).unwrap(),
        )
        .unwrap();

        let error = assembled(dir.path(), "test")
            .map(|_| ())
            .expect_err("invalid page refused");
        assert!(
            matches!(error, Error::PageShape(rfm_ir::app::PageShapeError::Neither(page)) if page == name)
        );
    }

    #[test]
    fn a_control_the_run_judged_after_the_data_path_is_not_listed_as_unjudged() {
        let data: DataScorecard = serde_json::from_value(json!({"scenarios": [
            {"scenario": "other", "worksheets": [
                {"name": "Orders", "domains": [{"field": "[ds].[Other]", "form": "rows", "uncaptured": true}]}
            ]},
            {"scenario": "default", "worksheets": [{"name": "Orders", "domains": [
                {"field": "[ds].[Region]", "form": "rows", "notEvaluable": "filtersNotCaptured"},
                {"field": "[ds].[Segment]", "form": "rows", "notEvaluable": "filtersNotCaptured"},
                {"field": "[ds].[Market]", "form": "rows", "notEvaluable": "filtersNotCaptured"},
                {"field": "[ds].[Year]", "form": "rows", "uncaptured": true, "error": "no domains"},
                {"field": "[ds].[Ship Mode]", "form": "rows", "outcome": "pass"},
                {"field": "[ds].[Channel]", "blockers": ["PLN0001 filterControl:all: all values"]}
            ]}]}
        ]}))
        .expect("data scorecard");
        let worksheets: Vec<WorksheetScore> = serde_json::from_value(json!([{
            "worksheet": "Orders", "planned": true, "dax": true,
            "domains": {
                "outcome": "fail",
                "passed": ["[ds].[Segment]"],
                "failures": ["[ds].[Market]: the control lists 2 value(s) where its worksheet's page shows 3"]
            }
        }]))
        .expect("worksheets");
        let found: Vec<(String, String, Option<String>)> = controls(&data, &worksheets)
            .into_iter()
            .map(|c| (c.field, c.cause, c.error))
            .collect();
        assert_eq!(
            found,
            [
                ("[ds].[Region]".into(), "filtersNotCaptured".into(), None),
                ("[ds].[Year]".into(), "domainsNotCaptured".into(), None),
                ("[ds].[Channel]".into(), "blocked".into(), None),
            ],
            "the default scenario's unjudged controls, less those the run judged on its pages"
        );
    }

    #[test]
    fn a_run_cut_off_in_its_directory_is_refused_and_nothing_is_read_from_it() {
        let dir = tempfile::tempdir().expect("a directory");
        let run = dir.path();
        std::fs::create_dir_all(run.join("data")).expect("data");
        let card = json!({
            "version": 6,
            "tool": {"version": "0", "commit": "c"},
            "workbook": {"file": "w.twbx", "sha256": "s", "viewUrl": "https://e"},
            "passed": true, "result": "passed", "tokens": 0,
            "gates": [], "dashboards": [], "worksheets": [], "steps": [],
            "placeholders": {}, "diagnostics": {},
            "artifacts": {"data.scorecard": "data/scorecard.json"}
        });
        let refused = |why: &str| {
            let error = locate(run).map(|_| ()).expect_err(why).to_string();
            assert!(error.contains(why), "{error}");
        };
        std::fs::write(run.join("scorecard.json"), card.to_string()).expect("scorecard");
        std::fs::write(run.join("data/scorecard.json"), r#"{"scenarios": []}"#).expect("data");
        assert!(locate(run).is_ok(), "a finished run is read");

        // Its report half rewritten, by a run of an earlier tool that left no mark.
        std::fs::write(run.join("data/scorecard.json"), r#"{"scenarios": ["#).expect("data");
        refused("its report `data.scorecard` cannot be read");
        // Another run started in it and was cut off before its first step ended.
        std::fs::write(run.join(crate::UNFINISHED), crate::UNFINISHED_TEXT).expect("mark");
        refused("this run did not finish (it was cut off, or is still going): it started");
        // Or after a step, before it wrote any scorecard: the app's directory leads to it too.
        std::fs::remove_file(run.join("scorecard.json")).expect("remove");
        std::fs::write(
            run.join(crate::PROVISIONAL),
            json!({"provisional": {"after": "g6", "pending": []}}).to_string(),
        )
        .expect("provisional");
        refused("it stopped after the step `g6`");
        let app = run.join("fleet/apps/w");
        std::fs::create_dir_all(app.join("migration")).expect("app");
        std::fs::write(app.join("migration/source-map.json"), "{}").expect("map");
        let error = locate(&app).map(|_| ()).expect_err("refused").to_string();
        assert!(error.contains("this run did not finish"), "{error}");
        // A half-written scorecard with no mark is refused, never read as empty.
        std::fs::remove_file(run.join(crate::PROVISIONAL)).expect("remove");
        std::fs::remove_file(run.join(crate::UNFINISHED)).expect("remove");
        std::fs::write(run.join("scorecard.json"), r#"{"version": 6, "tool""#).expect("half");
        refused("this run did not finish, or its directory was changed since");
    }
}
