//! Whole-workbook captures: the published view, then every listed sheet that holds a worksheet
//! no view has read yet.
//!
//! A view shows its own sheet (and, when the workbook shows tabs, the other visible tabs). A
//! dashboard that is hidden, or not a tab, is reached only at its own address, and that address
//! is not always its name without spaces. Tableau Public lists every sheet of a workbook with
//! its address, hidden sheets included, at a signed-out endpoint
//! (`/profile/api/workbook/<workbook>`): [`public_workbook_views`] reads it. On Tableau Server
//! and Tableau Cloud the equivalent is the REST API's views of a workbook, signed in; the
//! harness does not sign in, so it lists Tableau Public workbooks only.
//!
//! [`capture_workbook`] and [`capture_workbook_evidence`] capture the published view as usual,
//! then go through the listing in order. A sheet the published view showed is `published`; a
//! worksheet some view already read is `reached` and not opened; any other sheet is opened at
//! its own address in a browser of its own, with the default scenario only. The sheets of that
//! view that hold a worksheet no earlier view read are merged into the published view's default
//! scenario, each marked with the address it was read from, and the listed sheet is `captured`
//! (`nothingNew` when it held none). A view showing worksheets only is merged last, so that a
//! worksheet is read in a dashboard that holds it whenever the workbook has one, as the app
//! shows it. A listed view that cannot be read is `failed`, and its worksheets stay absent: the
//! gates then do not judge them, as before.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::time::{Duration, Instant};

use rfm_ir::oracle::{
    Evidence, EvidenceCapture, Failure, FailureReason, ListedSheet, ListedStatus, OracleCapture,
    SheetType, ViewProvenance,
};
use rfm_ir::{Diagnostic, Diagnostics};
use serde::Deserialize;

use super::evidence::{EvidenceRequest, ScreenshotTarget, capture_evidence};
use super::host::origin;
use super::session::capture;
use super::{CaptureRequest, OracleError, codes};

/// How long the listing request may take.
const LISTING_TIMEOUT: Duration = Duration::from_secs(30);

/// The origin whose signed-out listing endpoint the harness reads.
const PUBLIC_ORIGIN: &str = "https://public.tableau.com";

/// A sheet a workbook lists, with its own view address.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkbookView {
    /// Sheet name.
    pub name: String,
    /// The sheet's view address.
    pub url: String,
}

/// Every sheet of the Tableau Public workbook the view belongs to, hidden ones included, in the
/// workbook's order, read from Tableau Public's signed-out workbook endpoint.
///
/// # Errors
///
/// [`OracleError::InvalidRequest`] when the view is not a Tableau Public view (on Tableau
/// Server, list the workbook's views with the REST API, signed in, and capture each), and
/// [`OracleError::Listing`] when the endpoint cannot be read or returns no sheets.
pub fn public_workbook_views(view_url: &str) -> Result<Vec<WorkbookView>, OracleError> {
    let (origin, workbook) = public_workbook(view_url)?;
    let url = format!("{origin}/profile/api/workbook/{workbook}");
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .user_agent(concat!("rayfin-migrate/", env!("CARGO_PKG_VERSION")))
        .timeout_global(Some(LISTING_TIMEOUT))
        .build()
        .into();
    let failed = |message: String| OracleError::Listing {
        url: url.clone(),
        message,
    };
    let body = agent
        .get(&url)
        .call()
        .map_err(|error| failed(error.to_string()))?
        .body_mut()
        .with_config()
        .limit(16 * 1024 * 1024)
        .read_to_string()
        .map_err(|error| failed(error.to_string()))?;
    let views = parse_listing(&origin, &body).map_err(failed)?;
    if views.is_empty() {
        return Err(failed("the workbook lists no sheets".into()));
    }
    Ok(views)
}

/// The origin and the workbook's address name of a Tableau Public view URL
/// (`https://public.tableau.com/views/<workbook>/<sheet>`).
fn public_workbook(view_url: &str) -> Result<(String, String), OracleError> {
    let origin = origin(view_url)?;
    if origin != PUBLIC_ORIGIN {
        return Err(OracleError::InvalidRequest(format!(
            "a whole-workbook capture lists the sheets of a Tableau Public workbook only; on \
             Tableau Server or Tableau Cloud, list the workbook's views with the REST API \
             (`GET /api/<version>/sites/<site>/workbooks/<workbook>/views`, signed in) and \
             capture each: `{view_url}` is not on {PUBLIC_ORIGIN}"
        )));
    }
    let path = view_url[origin.len()..]
        .split(['?', '#'])
        .next()
        .unwrap_or_default();
    let mut parts = path.split('/').filter(|part| !part.is_empty());
    match (parts.next(), parts.next(), parts.next()) {
        (Some("views"), Some(workbook), Some(_)) => Ok((origin, workbook.to_owned())),
        _ => Err(OracleError::InvalidRequest(format!(
            "`{view_url}` is not a view address (`{PUBLIC_ORIGIN}/views/<workbook>/<sheet>`)"
        ))),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Listing {
    #[serde(default)]
    view_infos: Vec<ListedView>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ListedView {
    sheet_repo_url: String,
    sheet_title: String,
}

/// The listing's sheets as view addresses: `<workbook>/sheets/<sheet>` is
/// `<origin>/views/<workbook>/<sheet>`.
fn parse_listing(origin: &str, body: &str) -> Result<Vec<WorkbookView>, String> {
    let listing: Listing =
        serde_json::from_str(body).map_err(|error| format!("not a workbook listing: {error}"))?;
    listing
        .view_infos
        .into_iter()
        .map(|view| match view.sheet_repo_url.split_once("/sheets/") {
            Some((workbook, sheet))
                if !workbook.is_empty() && !sheet.is_empty() && !sheet.contains('/') =>
            {
                Ok(WorkbookView {
                    name: view.sheet_title,
                    url: format!("{origin}/views/{workbook}/{sheet}"),
                })
            }
            _ => Err(format!(
                "unexpected sheet address `{}` for `{}`",
                view.sheet_repo_url, view.sheet_title
            )),
        })
        .collect()
}

/// Captures the published view, then every listed sheet that holds a worksheet no earlier view
/// read, and merges them into one document; see the module documentation.
///
/// The request's scenarios apply to the published view only, and it must not name sheets.
/// `request.options.time_limit` limits each view; `workbook_limit` limits them all together.
///
/// # Errors
///
/// As [`capture`] for the published view (a [`OracleError::TimedOut`] included). A listed view
/// that cannot be read, or runs out of time, is recorded as `failed` instead, except for errors
/// of the machine (the browser, the host page, the page script), which stop the capture.
pub fn capture_workbook(
    request: &CaptureRequest,
    views: &[WorkbookView],
    workbook_limit: Option<Duration>,
) -> Result<OracleCapture, OracleError> {
    let started = Instant::now();
    reject_sheets(&request.options.sheets)?;
    let mut first = request.clone();
    first.options.time_limit = bounded(request.options.time_limit, workbook_limit);
    let mut published = capture(&first)?;
    let listed = walk(
        &mut published,
        views,
        started,
        workbook_limit,
        request.options.time_limit,
        |view, _, limit| {
            report(request, &format!("opening listed sheet `{}`", view.name));
            let mut sub = request.clone();
            sub.view_url.clone_from(&view.url);
            sub.scenarios = Vec::new();
            sub.options.time_limit = limit;
            capture(&sub)
        },
    )?;
    published.source.workbook_sheets = listed;
    Ok(published)
}

/// The evidence counterpart of [`capture_workbook`]. Each other view starts at the published
/// view's final viewport; its screenshots go to a subdirectory `vNN` (the listing index) of the
/// screenshot directory.
///
/// # Errors
///
/// As [`capture_workbook`]; screenshots that cannot be written are an [`OracleError::Io`].
pub fn capture_workbook_evidence(
    request: &EvidenceRequest,
    views: &[WorkbookView],
    workbook_limit: Option<Duration>,
) -> Result<EvidenceCapture, OracleError> {
    let started = Instant::now();
    reject_sheets(&request.options.sheets)?;
    let mut first = request.clone();
    first.options.time_limit = bounded(request.options.time_limit, workbook_limit);
    let mut published = capture_evidence(&first)?;
    let viewport = published.viewport;
    let listed = walk(
        &mut published,
        views,
        started,
        workbook_limit,
        request.options.time_limit,
        |view, index, limit| {
            report_evidence(request, &format!("opening listed sheet `{}`", view.name));
            let mut sub = request.clone();
            sub.view_url.clone_from(&view.url);
            sub.scenarios = Vec::new();
            sub.options.time_limit = limit;
            sub.options.viewport = viewport;
            sub.evidence.screenshots = request
                .evidence
                .screenshots
                .as_ref()
                .map(|target| sub_target(target, index));
            let result = capture_evidence(&sub);
            if result.is_err()
                && let Some(target) = &sub.evidence.screenshots
            {
                let _ = std::fs::remove_dir_all(&target.dir);
            }
            result
        },
    )?;
    // Screenshots of the sheets that were not kept belong to no document.
    if let Some(target) = &request.evidence.screenshots {
        for index in 0..views.len() {
            let sub = sub_target(target, index);
            tidy_screenshots(&sub.dir, &published, &sub.reference_prefix);
        }
    }
    published.workbook_sheets = listed;
    Ok(published)
}

/// The tighter of two optional limits.
fn bounded(limit: Option<Duration>, other: Option<Duration>) -> Option<Duration> {
    match (limit, other) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    }
}

fn reject_sheets(sheets: &[String]) -> Result<(), OracleError> {
    if sheets.is_empty() {
        Ok(())
    } else {
        Err(OracleError::InvalidRequest(
            "a whole-workbook capture visits every sheet: it cannot be limited to named sheets"
                .into(),
        ))
    }
}

fn report(request: &CaptureRequest, line: &str) {
    if let Some(progress) = &request.options.progress {
        progress(line);
    }
}

fn report_evidence(request: &EvidenceRequest, line: &str) {
    if let Some(progress) = &request.options.progress {
        progress(line);
    }
}

/// The screenshot target of the listed view at `index`.
fn sub_target(target: &ScreenshotTarget, index: usize) -> ScreenshotTarget {
    let name = format!("v{index:02}");
    ScreenshotTarget {
        dir: target.dir.join(&name),
        reference_prefix: format!("{}{name}/", target.reference_prefix),
    }
}

/// A capture document that other views can be merged into.
trait Document: Sized {
    /// The names of the sheets visited in the default scenario.
    fn sheet_names(&self) -> BTreeSet<String>;
    /// The worksheets read in the default scenario.
    fn worksheets(&self) -> BTreeSet<String>;
    /// Whether the default scenario shows worksheets only (no dashboard, no story).
    fn worksheets_only(&self) -> bool;
    /// The viewport.
    fn viewport(&self) -> rfm_ir::oracle::Size;
    /// The harness's findings.
    fn diagnostics(&mut self) -> &mut Diagnostics;
    /// Moves into `self` the default scenario's sheets of `other` that hold a worksheet of
    /// `new`, marked with `url`, and what goes with them; returns how many were kept.
    fn absorb(&mut self, other: Self, url: &str, new: &BTreeSet<String>) -> usize;
}

/// The outcome of opening one listed view.
enum Opened<T> {
    Done(Box<T>),
    Failed(Failure),
}

/// Goes through the listing: opens what must be opened (through `open`, given the view, its
/// listing index and its time limit) and merges it into `published`; returns the listing's
/// statuses.
fn walk<T: Document>(
    published: &mut T,
    views: &[WorkbookView],
    started: Instant,
    workbook_limit: Option<Duration>,
    view_limit: Option<Duration>,
    mut open: impl FnMut(&WorkbookView, usize, Option<Duration>) -> Result<T, OracleError>,
) -> Result<Vec<ListedSheet>, OracleError> {
    let shown = published.sheet_names();
    let mut reached = published.worksheets();
    let viewport = published.viewport();
    let mut listed: Vec<ListedSheet> = views
        .iter()
        .map(|view| ListedSheet {
            name: view.name.clone(),
            url: view.url.clone(),
            status: ListedStatus::Published,
            failure: None,
            viewport: None,
        })
        .collect();
    // Views showing worksheets only, merged once every other view has been.
    let mut deferred: Vec<(usize, T)> = Vec::new();
    for (index, view) in views.iter().enumerate() {
        if shown.contains(&view.name) {
            continue;
        }
        if reached.contains(&view.name) {
            listed[index].status = ListedStatus::Reached;
            continue;
        }
        let limit = match remaining(started, workbook_limit) {
            Some(left) if left.is_zero() => {
                fail(
                    published,
                    &mut listed[index],
                    Failure::new(
                        FailureReason::Timeout,
                        "the whole-workbook time limit passed before this view was opened",
                    ),
                );
                continue;
            }
            Some(left) => bounded(view_limit, Some(left)),
            None => view_limit,
        };
        let document = match opened(open(view, index, limit))? {
            Opened::Done(document) => *document,
            Opened::Failed(failure) => {
                fail(published, &mut listed[index], failure);
                continue;
            }
        };
        if document.viewport() != viewport {
            listed[index].viewport = Some(document.viewport());
        }
        if document.worksheets_only() {
            deferred.push((index, document));
            continue;
        }
        listed[index].status = merge(published, &mut reached, document, &view.url);
    }
    for (index, document) in deferred {
        listed[index].status = merge(published, &mut reached, document, &views[index].url);
    }
    Ok(listed)
}

fn remaining(started: Instant, limit: Option<Duration>) -> Option<Duration> {
    limit.map(|limit| limit.saturating_sub(started.elapsed()))
}

fn merge<T: Document>(
    published: &mut T,
    reached: &mut BTreeSet<String>,
    document: T,
    url: &str,
) -> ListedStatus {
    let new: BTreeSet<String> = document.worksheets().difference(reached).cloned().collect();
    if new.is_empty() {
        return ListedStatus::NothingNew;
    }
    published.absorb(document, url, &new);
    reached.extend(new);
    ListedStatus::Captured
}

/// A listed view's outcome: what concerns that view alone is recorded; what concerns the
/// machine stops the capture.
fn opened<T>(result: Result<T, OracleError>) -> Result<Opened<T>, OracleError> {
    let failure = match result {
        Ok(document) => return Ok(Opened::Done(Box::new(document))),
        Err(OracleError::TimedOut { limit, during }) => Failure::new(
            FailureReason::Timeout,
            format!(
                "the view did not finish within {} s (last step: {during})",
                limit.as_secs()
            ),
        ),
        Err(error @ (OracleError::LoadFailed { .. } | OracleError::Cdp(_))) => {
            Failure::new(FailureReason::ApiError, error.to_string())
        }
        Err(OracleError::Tableau { action, failure }) => Failure {
            message: format!("{action}: {}", failure.message),
            ..failure
        },
        Err(error) => return Err(error),
    };
    Ok(Opened::Failed(failure))
}

fn fail<T: Document>(published: &mut T, listed: &mut ListedSheet, failure: Failure) {
    listed.status = ListedStatus::Failed;
    listed.failure = Some(failure);
    published.diagnostics().push(failed_view(listed));
}

/// The diagnostics of another view, each prefixed with the view.
fn prefixed(diagnostics: Diagnostics, url: &str) -> impl Iterator<Item = Diagnostic> {
    diagnostics.into_iter().map(move |mut diagnostic| {
        diagnostic.message = format!("view `{url}`: {}", diagnostic.message);
        diagnostic
    })
}

impl Document for OracleCapture {
    fn sheet_names(&self) -> BTreeSet<String> {
        self.scenarios
            .first()
            .map(|scenario| scenario.sheets.iter().map(|s| s.name.clone()).collect())
            .unwrap_or_default()
    }

    fn worksheets(&self) -> BTreeSet<String> {
        self.scenarios
            .first()
            .map(|scenario| {
                scenario
                    .sheets
                    .iter()
                    .flat_map(|sheet| &sheet.worksheets)
                    .map(|worksheet| worksheet.name.clone())
                    .collect()
            })
            .unwrap_or_default()
    }

    fn worksheets_only(&self) -> bool {
        self.scenarios.first().is_some_and(|scenario| {
            scenario
                .sheets
                .iter()
                .all(|sheet| sheet.sheet_type == SheetType::Worksheet)
        })
    }

    fn viewport(&self) -> rfm_ir::oracle::Size {
        self.source.viewport
    }

    fn diagnostics(&mut self) -> &mut Diagnostics {
        &mut self.diagnostics
    }

    fn absorb(&mut self, other: Self, url: &str, new: &BTreeSet<String>) -> usize {
        let Some(mut theirs) = other.scenarios.into_iter().next() else {
            return 0;
        };
        let Some(ours) = self.scenarios.first_mut() else {
            return 0;
        };
        let mut kept = 0;
        for mut sheet in theirs.sheets {
            if sheet.worksheets.iter().any(|w| new.contains(&w.name)) {
                sheet.view = Some(url.to_owned());
                ours.sheets.push(sheet);
                kept += 1;
            }
        }
        let mut known: BTreeSet<String> = ours
            .state
            .filters
            .iter()
            .map(|f| f.worksheet.clone())
            .collect();
        theirs
            .state
            .filters
            .retain(|f| new.contains(&f.worksheet) && known.insert(f.worksheet.clone()));
        ours.state.filters.append(&mut theirs.state.filters);
        ours.state
            .filters
            .sort_by(|a, b| a.worksheet.cmp(&b.worksheet));
        let mut parameters: BTreeMap<String, _> = self
            .parameters
            .drain(..)
            .map(|p| (p.name.clone(), p))
            .collect();
        for parameter in other.parameters {
            parameters
                .entry(parameter.name.clone())
                .or_insert(parameter);
        }
        self.parameters = parameters.into_values().collect();
        self.diagnostics.extend(prefixed(other.diagnostics, url));
        self.provenance.views.push(ViewProvenance {
            url: url.to_owned(),
            captured_at: other.provenance.captured_at,
            clock: other.provenance.clock,
        });
        kept
    }
}

impl Document for EvidenceCapture {
    fn sheet_names(&self) -> BTreeSet<String> {
        self.scenarios
            .first()
            .map(|scenario| scenario.sheets.iter().map(|s| s.name.clone()).collect())
            .unwrap_or_default()
    }

    fn worksheets(&self) -> BTreeSet<String> {
        self.scenarios
            .first()
            .map(|scenario| {
                scenario
                    .sheets
                    .iter()
                    .flat_map(|sheet| {
                        let own =
                            (sheet.sheet_type == SheetType::Worksheet).then(|| sheet.name.clone());
                        sheet
                            .zones
                            .iter()
                            .filter_map(|zone| zone.worksheet.clone())
                            .chain(own)
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    fn worksheets_only(&self) -> bool {
        self.scenarios.first().is_some_and(|scenario| {
            scenario
                .sheets
                .iter()
                .all(|sheet| sheet.sheet_type == SheetType::Worksheet)
        })
    }

    fn viewport(&self) -> rfm_ir::oracle::Size {
        self.viewport
    }

    fn diagnostics(&mut self) -> &mut Diagnostics {
        &mut self.diagnostics
    }

    fn absorb(&mut self, other: Self, url: &str, new: &BTreeSet<String>) -> usize {
        let Some(theirs) = other.scenarios.into_iter().next() else {
            return 0;
        };
        let Some(ours) = self.scenarios.first_mut() else {
            return 0;
        };
        let mut kept = 0;
        for mut sheet in theirs.sheets {
            let holds = sheet
                .zones
                .iter()
                .filter_map(|zone| zone.worksheet.as_ref())
                .chain((sheet.sheet_type == SheetType::Worksheet).then_some(&sheet.name))
                .any(|worksheet| new.contains(worksheet));
            if holds {
                sheet.view = Some(url.to_owned());
                ours.sheets.push(sheet);
                kept += 1;
            }
        }
        if let (Evidence::Captured(ours), Evidence::Captured(theirs)) =
            (&mut self.fonts, other.fonts)
        {
            let all: BTreeSet<String> = ours.drain(..).chain(theirs).collect();
            ours.extend(all);
        }
        self.diagnostics.extend(prefixed(other.diagnostics, url));
        self.provenance.views.push(ViewProvenance {
            url: url.to_owned(),
            captured_at: other.provenance.captured_at,
            clock: other.provenance.clock,
        });
        kept
    }
}

/// Removes the screenshots in a listed view's directory that the document does not reference,
/// and the directory when it is then empty.
fn tidy_screenshots(dir: &Path, evidence: &EvidenceCapture, prefix: &str) {
    let kept: BTreeSet<&str> = evidence
        .scenarios
        .iter()
        .flat_map(|scenario| &scenario.sheets)
        .flat_map(|sheet| [&sheet.screenshot, &sheet.marks_screenshot])
        .filter_map(|shot| shot.as_ref()?.captured())
        .filter_map(|shot| shot.file.strip_prefix(prefix))
        .collect();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        if !kept.contains(name.to_string_lossy().as_ref()) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
    let _ = std::fs::remove_dir(dir);
}

/// The diagnostic recorded for a listed view that could not be read.
fn failed_view(listed: &ListedSheet) -> Diagnostic {
    let why = listed
        .failure
        .as_ref()
        .map_or_else(String::new, |failure| format!(": {failure}"));
    Diagnostic::warning(
        codes::LISTED_VIEW_FAILED,
        format!(
            "the listed sheet `{}` could not be read at `{}`{why}; its worksheets are absent",
            listed.name, listed.url
        ),
    )
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    const ORIGIN: &str = "https://public.tableau.com";

    #[test]
    fn listing_addresses_become_view_urls() {
        let body = json!({
            "defaultViewName": "Main",
            "viewInfos": [
                {"sheetRepoUrl": "Book/sheets/Main", "sheetTitle": "Main"},
                {"sheetRepoUrl": "Book/sheets/DashA_1", "sheetTitle": "Dash A"},
            ],
        })
        .to_string();
        assert_eq!(
            parse_listing(ORIGIN, &body).unwrap(),
            [
                WorkbookView {
                    name: "Main".into(),
                    url: format!("{ORIGIN}/views/Book/Main"),
                },
                WorkbookView {
                    name: "Dash A".into(),
                    url: format!("{ORIGIN}/views/Book/DashA_1"),
                },
            ]
        );
        let odd = json!({"viewInfos": [{"sheetRepoUrl": "Book/Main", "sheetTitle": "Main"}]});
        assert!(parse_listing(ORIGIN, &odd.to_string()).is_err());
        assert!(parse_listing(ORIGIN, "<html>").is_err());
    }

    #[test]
    fn only_tableau_public_views_are_listed() {
        assert_eq!(
            public_workbook("https://public.tableau.com/views/Book/Main?:embed=y").unwrap(),
            (ORIGIN.to_owned(), "Book".to_owned())
        );
        let server = public_workbook("https://tableau.example.test/views/Book/Main");
        assert!(
            matches!(&server, Err(OracleError::InvalidRequest(m)) if m.contains("REST API")),
            "{server:?}"
        );
        assert!(public_workbook("https://public.tableau.com/profile/someone").is_err());
    }

    /// A data capture whose default scenario visits `sheets`: (name, type, worksheets).
    fn data(url: &str, sheets: &[(&str, &str, &[&str])]) -> OracleCapture {
        let sheets: Vec<Value> = sheets
            .iter()
            .map(|(name, kind, worksheets)| {
                json!({
                    "name": name,
                    "sheetType": kind,
                    "worksheets": worksheets.iter().map(|w| json!({
                        "name": w,
                        "data": {"status": "failed", "reason": "noColumns", "message": ""},
                        "timings": {"readMs": 0},
                    })).collect::<Vec<_>>(),
                    "timings": {},
                })
            })
            .collect();
        let filters: Vec<Value> = sheets
            .iter()
            .flat_map(|sheet| sheet["worksheets"].as_array().unwrap().clone())
            .map(|w| json!({"worksheet": w["name"], "filters": {"status": "captured", "filters": []}}))
            .collect();
        serde_json::from_value(json!({
            "schemaVersion": 3,
            "source": {
                "viewUrl": url, "workbook": "Book", "initialSheet": "", "publishedSheets": [],
                "viewport": {"width": 1600, "height": 1100},
            },
            "provenance": {
                "capturedAt": format!("at {url}"),
                "browser": {"name": "", "version": "", "userAgent": ""},
                "harnessVersion": "", "embeddingApi": "",
            },
            "timings": {"firstInteractiveMs": 0, "loadAttempts": 1, "totalMs": 0},
            "parameters": [],
            "scenarios": [{
                "id": "default",
                "state": {"activeSheet": "", "parameters": [], "filters": filters},
                "sheets": sheets,
                "timings": {"totalMs": 0},
            }],
        }))
        .unwrap()
    }

    fn view(name: &str) -> WorkbookView {
        WorkbookView {
            name: name.into(),
            url: format!("{ORIGIN}/views/Book/{}", name.replace(' ', "")),
        }
    }

    #[test]
    fn listed_sheets_are_opened_only_for_worksheets_no_view_read() {
        let mut published = data("published", &[("Main", "dashboard", &["A", "B"])]);
        let views: Vec<WorkbookView> = ["A", "Main", "W", "Hidden", "Old", "Broken", "E"]
            .into_iter()
            .map(view)
            .collect();
        let mut opened = Vec::new();
        let listed = walk(
            &mut published,
            &views,
            Instant::now(),
            None,
            None,
            |view, _, _| {
                opened.push(view.name.clone());
                match view.name.as_str() {
                    // A worksheet view listed before the dashboard that holds it.
                    "W" => Ok(data(&view.url, &[("C", "worksheet", &["C"])])),
                    "Hidden" => Ok(data(
                        &view.url,
                        &[
                            ("Hidden", "dashboard", &["C", "D"]),
                            ("D", "worksheet", &["D"]),
                            ("A", "worksheet", &["A"]),
                        ],
                    )),
                    "Old" => Ok(data(&view.url, &[("Old", "dashboard", &["A"])])),
                    "Broken" => Err(OracleError::LoadFailed {
                        attempts: 3,
                        message: "no".into(),
                    }),
                    _ => Ok(data(&view.url, &[("E", "worksheet", &["E"])])),
                }
            },
        )
        .unwrap();
        assert_eq!(opened, ["W", "Hidden", "Old", "Broken", "E"]);
        let statuses: Vec<_> = listed.iter().map(|l| l.status.as_str()).collect();
        assert_eq!(
            statuses,
            [
                "reached",
                "published",
                "nothingNew",
                "captured",
                "nothingNew",
                "failed",
                "captured"
            ]
        );
        assert_eq!(
            listed[5].failure.as_ref().map(|f| f.reason),
            Some(FailureReason::ApiError)
        );
        let sheets: Vec<_> = published.scenarios[0]
            .sheets
            .iter()
            .map(|s| (s.name.as_str(), s.view.as_deref()))
            .collect();
        assert_eq!(
            sheets,
            [
                ("Main", None),
                ("Hidden", Some(views[3].url.as_str())),
                ("D", Some(views[3].url.as_str())),
                ("E", Some(views[6].url.as_str())),
            ]
        );
        let filters: Vec<_> = published.scenarios[0]
            .state
            .filters
            .iter()
            .map(|f| f.worksheet.as_str())
            .collect();
        assert_eq!(filters, ["A", "B", "C", "D", "E"]);
        assert!(published.is_merged());
        assert_eq!(published.provenance.views.len(), 2);
        assert_eq!(
            published.captured_at(Some(&views[3].url)),
            format!("at {}", views[3].url)
        );
        assert_eq!(published.captured_at(None), "at published");
        assert_eq!(
            published
                .diagnostics
                .iter()
                .filter(|d| d.code == codes::LISTED_VIEW_FAILED)
                .count(),
            1
        );
    }

    #[test]
    fn the_workbook_limit_fails_the_views_left_and_machine_errors_stop() {
        let mut published = data("published", &[("Main", "dashboard", &["A"])]);
        let views = [view("Hidden")];
        let listed = walk(
            &mut published,
            &views,
            Instant::now(),
            Some(Duration::ZERO),
            None,
            |_, _, _| -> Result<OracleCapture, OracleError> { unreachable!() },
        )
        .unwrap();
        assert_eq!(listed[0].status, ListedStatus::Failed);
        assert_eq!(
            listed[0].failure.as_ref().map(|f| f.reason),
            Some(FailureReason::Timeout)
        );

        let mut limits = Vec::new();
        let listed = walk(
            &mut published,
            &views,
            Instant::now(),
            Some(Duration::from_secs(600)),
            Some(Duration::from_secs(60)),
            |_, _, limit| {
                limits.push(limit);
                Err(OracleError::TimedOut {
                    limit: Duration::from_secs(60),
                    during: "loading".into(),
                })
            },
        )
        .unwrap();
        assert_eq!(limits, [Some(Duration::from_secs(60))]);
        assert_eq!(
            listed[0].failure.as_ref().map(|f| f.reason),
            Some(FailureReason::Timeout)
        );

        let stopped = walk(
            &mut published,
            &views,
            Instant::now(),
            None,
            None,
            |_, _, _| -> Result<OracleCapture, OracleError> {
                Err(OracleError::BrowserStart("gone".into()))
            },
        );
        assert!(matches!(stopped, Err(OracleError::BrowserStart(_))));
    }

    #[test]
    fn evidence_reaches_the_worksheets_its_zones_show() {
        let evidence: EvidenceCapture = serde_json::from_value(json!({
            "schemaVersion": 3, "viewUrl": "v",
            "provenance": {
                "capturedAt": "", "browser": {"name": "", "version": "", "userAgent": ""},
                "harnessVersion": "", "embeddingApi": "",
            },
            "viewport": {"width": 1, "height": 1},
            "fonts": {"status": "captured", "value": []},
            "scenarios": [{"id": "default", "totalMs": 0, "sheets": [
                {"name": "Main", "sheetType": "dashboard", "zones": [
                    {"id": 1, "kind": "viz", "rect": {"x": 0, "y": 0, "width": 1, "height": 1},
                     "worksheet": "A"},
                    {"id": 2, "kind": "text", "rect": {"x": 0, "y": 0, "width": 1, "height": 1}},
                ]},
                {"name": "B", "sheetType": "worksheet", "zones": []},
            ]}],
            "timings": {"firstInteractiveMs": 0, "loadAttempts": 1, "totalMs": 0},
        }))
        .unwrap();
        assert_eq!(
            Document::worksheets(&evidence),
            BTreeSet::from(["A".to_owned(), "B".to_owned()])
        );
        assert!(!evidence.worksheets_only());
    }
}
