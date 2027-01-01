//! What `census report` says of saved dashboards as they open: how many have a query written for
//! every worksheet a viewer sees first. The census builds no app and runs no query, so this does
//! not say that data comes, or that a number is Tableau's.

use std::collections::BTreeSet;
use std::path::Path;

use rfm_ir::app::{AppInput, SheetModule, ZoneRender};
use rfm_ir::layout::ZoneContent;
use serde::Serialize;
use serde_json::Value;

use super::read_json;

/// The saved dashboards of a workbook, or of all. All counts but `saved` are of those that show
/// a worksheet when they open.
#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct Counts {
    /// The workbook; none in the total.
    #[serde(skip_serializing_if = "Option::is_none")]
    id: Option<String>,
    saved: usize,
    with_worksheets: usize,
    query_behind_every: usize,
    query_not_behind_every: usize,
    four_or_more: usize,
    four_or_more_query_behind_every: usize,
    /// A query behind every worksheet, and nothing the assembler counts as unfinished.
    nothing_unfinished: usize,
}

/// `dashboardsAtOpening` in `report.json`.
#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AtOpening {
    total: Counts,
    workbooks: Vec<Counts>,
    /// In no count above: no app, an app input that cannot be read, or the app name of another
    /// workbook (it comes from the file name alone, so one input may have replaced the other).
    not_counted: Vec<String>,
}

/// Counts the workbooks `ids` of the census in `dir`.
pub fn count(dir: &Path, ids: &[String]) -> AtOpening {
    let card = |id: &String| read_json(&dir.join("runs").join(id).join("assemble.json"));
    let cards: Vec<Value> = ids.iter().map(|id| card(id).unwrap_or_default()).collect();
    let mut out = AtOpening::default();
    for (id, card) in ids.iter().zip(&cards) {
        let same = |other: &&Value| other["app"] == card["app"];
        let app = card["app"].as_str();
        let counts = app
            .filter(|_| cards.iter().filter(same).count() == 1)
            .and_then(|app| app_input(dir, app))
            .and_then(|input| dashboards(&input, &mut out.total));
        let id = id.clone();
        match counts {
            Some(counts) => out.workbooks.push(Counts {
                id: Some(id),
                ..counts
            }),
            None => out.not_counted.push(id),
        }
    }
    out
}

/// The newest app input of `app`: a workbook run again can be assembled in another `fleet-<n>`.
fn app_input(dir: &Path, app: &str) -> Option<AppInput> {
    let (_, path) = std::fs::read_dir(dir)
        .ok()?
        .filter_map(Result::ok)
        .filter(|entry| entry.file_name().to_string_lossy().starts_with("fleet-"))
        .map(|fleet| fleet.path().join("runs").join(app).join("app-input.json"))
        .filter_map(|path| Some((path.metadata().ok()?.modified().ok()?, path)))
        .max()?;
    read_json(&path).ok()
}

/// Counts an app's dashboards, in `total` too; `None`, and nothing counted, when a page does not
/// say what it is and how it is laid out.
fn dashboards(app: &AppInput, total: &mut Counts) -> Option<Counts> {
    let pages: Option<Vec<_>> = (app.dashboards.iter())
        .map(|page| Some((page, page.page_spec().ok()?.kind, page.plan.as_ref()?)))
        .collect();
    let has_query = |sheet: &&SheetModule| {
        sheet.blockers.is_empty() && app.query(&sheet.query).is_some_and(|q| q.dax.is_some())
    };
    let mut own = Counts::default();
    for (page, _, plan) in pages?.iter().filter(|(_, kind, _)| kind.is_dashboard()) {
        // From the plan: a worksheet the app leaves out is one without a query.
        let opening: BTreeSet<_> = (plan.zones.iter())
            .filter(|zone| zone.visibility.initially_visible)
            .filter_map(|zone| match &zone.content {
                Some(ZoneContent::Worksheet { worksheet }) => Some(worksheet),
                _ => None,
            })
            .collect();
        let on = |name: &str| (page.toggles.iter()).any(|t| t.name == name && t.initially_shown);
        let shown = || (page.zones.iter()).filter(|z| z.shown_by.as_deref().is_none_or(on));
        let queried: Vec<_> = shown()
            .filter_map(|zone| match &zone.content {
                ZoneRender::Sheet { sheet, .. } => app.sheet(sheet).filter(has_query),
                _ => None,
            })
            .collect();
        let any = !opening.is_empty();
        let four = opening.len() >= 4;
        let every = any && (opening.iter()).all(|id| queried.iter().any(|s| s.id == **id));
        let finished = page.omissions.is_empty()
            && queried.iter().all(|s| s.omissions.is_empty())
            && shown().all(|zone| zone.content.unfinished().is_none());
        for n in [&mut own, &mut *total] {
            n.saved += 1;
            n.with_worksheets += usize::from(any);
            n.query_behind_every += usize::from(every);
            n.query_not_behind_every += usize::from(any && !every);
            n.four_or_more += usize::from(four);
            n.four_or_more_query_behind_every += usize::from(four && every);
            n.nothing_unfinished += usize::from(every && finished);
        }
    }
    Some(own)
}

impl AtOpening {
    /// The report's section: counts, and no workbook's name.
    pub fn markdown(&self) -> String {
        let n = &self.total;
        format!(
            "\n## Saved dashboards at opening\n\n\
             - with a query behind every worksheet: {} of {}\n\
             - the same, with four or more worksheets: {} of {}\n\
             - with a query behind every worksheet, and nothing marked unfinished: {} of {1}\n\
             - workbooks not counted (no app to read, or two with one app name): {}\n\n\
             Counted are the dashboards that show a worksheet when they open, and the worksheets \
             they show then. A query behind a worksheet means that the tool wrote one for a chart \
             of the app: the app was not built, no query ran, and no number was compared with \
             Tableau. Each workbook's counts are in `report.json`, under `dashboardsAtOpening`.\n",
            n.query_behind_every,
            n.with_worksheets,
            n.four_or_more_query_behind_every,
            n.four_or_more,
            n.nothing_unfinished,
            self.not_counted.len(),
        )
    }
}
