//! What a viewer of the published workbook can reach, and so what a migration must carry: the one
//! definition of the app's worksheets and of a *wholly migrated* workbook, which the run's
//! portfolio and the census both count by.
//!
//! A worksheet is the app's when a viewer can reach it: it is on a dashboard, a worksheet the app
//! shows draws it in its tooltip, or the published workbook shows it as a tab of its own (a
//! window that is not hidden). A hidden or unused worksheet is not the app's. A worksheet that
//! only a story shows is not the app's either (a story is not part of the app; the data plan
//! plans it, as the resolver calls it visible).
//!
//! A workbook is wholly migrated when its app is complete (no placeholder and no omission), every
//! app worksheet is planned, and the app shows every app worksheet as the workbook does. The app
//! has a page for each dashboard and for each worksheet published as a tab, and its tooltips draw
//! no worksheet: a worksheet shown in a tooltip (`vizInTooltip`) keeps the workbook from being
//! wholly migrated by that cause. A worksheet reached only as a tab is judged like any other
//! when the app draws it on a page of its own; an app without that page, as one emitted before
//! the app had such pages, holds it back (`standaloneSheet`).
//!
//! In a run, wholly migrated also requires that every app worksheet the app draws on a page (a
//! dashboard, or a page of its own) shows Tableau's tooltips: compared and agreeing, or switched
//! off on both sides ([`Migrated::hold_tooltips`]). A worksheet drawn only on a page of its own
//! is held until Tableau's capture hovers such pages. The census cannot hover: what it counts is
//! wholly migrated as planned, tooltips not evaluated.

use std::collections::{BTreeMap, BTreeSet};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::semantic::SemanticModel;
use crate::workbook::{WindowClass, Workbook};

/// How a viewer reaches a worksheet.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum Reach {
    /// On a dashboard.
    Dashboard,
    /// In the tooltip of an app worksheet.
    Tooltip,
    /// As a tab of its own in the published workbook.
    Tab,
}

/// One of the app's worksheets.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AppWorksheet {
    /// The worksheet's name.
    pub name: String,
    /// Every way a viewer reaches it, sorted.
    pub reach: Vec<Reach>,
}

/// The cause of an app worksheet reached only as a tab that the app has no page for.
pub const STANDALONE_SHEET: &str = "standaloneSheet";
/// The cause of an app worksheet shown in a tooltip: the app's tooltips draw no worksheet.
pub const VIZ_IN_TOOLTIP: &str = "vizInTooltip";
/// The cause of a workbook without an app.
pub const NO_APP: &str = "noApp";
/// The cause of a workbook with no app worksheet.
pub const NO_WORKSHEET: &str = "noWorksheet";
/// The cause of an app worksheet planned without generated DAX.
pub const NO_QUERY: &str = "query";
/// The cause of an app worksheet the data plan does not have.
pub const NOT_PLANNED: &str = "notPlanned";
/// The family of the causes of an app worksheet whose tooltips do not pass in a run:
/// `tooltips:differing`, `tooltips:hoverMissed`, … ([`Migrated::hold_tooltips`]).
pub const TOOLTIPS: &str = "tooltips";

/// The app's worksheets, in the workbook's order.
///
/// The tooltip rule reads the resolver's [`crate::semantic::view::Visibility::tooltips`], which
/// lists hosts the resolver calls visible: a worksheet in the tooltip of a worksheet reached only
/// as a tab is not counted.
#[must_use]
pub fn app_worksheets(workbook: &Workbook, model: &SemanticModel) -> Vec<AppWorksheet> {
    let tabs: BTreeSet<&str> = workbook
        .windows
        .iter()
        .filter(|w| {
            !w.hidden
                && w.class
                    .as_ref()
                    .is_none_or(|c| *c == WindowClass::Worksheet)
        })
        .map(|w| w.sheet.as_str())
        .collect();
    let mut reach: BTreeMap<&str, BTreeSet<Reach>> = BTreeMap::new();
    for sheet in &model.worksheets {
        let entry = reach.entry(sheet.name.as_str()).or_default();
        if !sheet.visibility.dashboards.is_empty() {
            entry.insert(Reach::Dashboard);
        }
        if tabs.contains(sheet.name.as_str()) {
            entry.insert(Reach::Tab);
        }
    }
    // A tooltip shows a worksheet to a viewer when its host is an app worksheet, to a fixed point.
    let names: BTreeMap<&crate::NodeId, &str> = model
        .worksheets
        .iter()
        .map(|s| (&s.id, s.name.as_str()))
        .collect();
    loop {
        let mut changed = false;
        for sheet in &model.worksheets {
            let reached = sheet.visibility.tooltips.iter().any(|host| {
                names
                    .get(host)
                    .is_some_and(|h| reach.get(h).is_some_and(|r| !r.is_empty()))
            });
            if reached
                && let Some(entry) = reach.get_mut(sheet.name.as_str())
                && entry.insert(Reach::Tooltip)
            {
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    model
        .worksheets
        .iter()
        .filter_map(|sheet| {
            let reach = reach.get(sheet.name.as_str())?;
            (!reach.is_empty()).then(|| AppWorksheet {
                name: sheet.name.clone(),
                reach: reach.iter().copied().collect(),
            })
        })
        .collect()
}

/// Whether a workbook is wholly migrated, and what keeps it from it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Migrated {
    /// The app's worksheets ([`app_worksheets`]).
    pub worksheets: Vec<AppWorksheet>,
    /// Of them, planned (with generated DAX, where the caller knows it).
    pub planned: usize,
    /// The worksheets of the data plan (those the resolver calls visible).
    pub plan_worksheets: usize,
    /// Of them, planned.
    pub plan_planned: usize,
    /// Whether the app was emitted with no placeholder and no omission.
    pub app_complete: bool,
    /// What keeps the workbook from being wholly migrated, by cause: the family of a plan
    /// blocker (`totals`, `generated`, …) or of a placeholder or omission, [`STANDALONE_SHEET`],
    /// [`VIZ_IN_TOOLTIP`], [`NO_APP`], [`NO_WORKSHEET`]; how many worksheets (for a placeholder,
    /// how many places the app draws one) it holds back.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub causes: BTreeMap<String, usize>,
}

impl Migrated {
    /// Wholly migrated: nothing holds it back.
    #[must_use]
    pub fn wholly(&self) -> bool {
        self.causes.is_empty()
    }

    /// A complete app and every worksheet of the plan planned: the census's count before the app's
    /// worksheets defined it.
    #[must_use]
    pub fn plan_wholly(&self) -> bool {
        self.app_complete && self.plan_worksheets > 0 && self.plan_planned == self.plan_worksheets
    }

    /// The one cause that holds the workbook back, when there is exactly one.
    #[must_use]
    pub fn sole_cause(&self) -> Option<(&str, usize)> {
        match self.causes.iter().collect::<Vec<_>>().as_slice() {
            [(cause, n)] => Some((cause.as_str(), **n)),
            _ => None,
        }
    }

    /// Holds the workbook back for tooltips, as only a run can: each app worksheet the app
    /// draws on a page, a dashboard's or its own (`pages`, as for [`migrated`]), is looked up in
    /// `tooltips`, which gives the cause by which its tooltips do not pass (`differing`,
    /// `hoverMissed`, `noEvidence`; a page of its own is compared from the hovers Tableau's
    /// capture made on the worksheet's tab; `None`: they pass). A worksheet `tooltips` does not
    /// name is held as `notRun`, unless `held` says something else holds it back already (not
    /// planned, a placeholder, drawn without part of it): its tooltips are then not a cause of
    /// their own, nor are those of a worksheet reached only as a tab with no page
    /// ([`STANDALONE_SHEET`]).
    /// The census cannot hover, so it never calls this, and says so in its line.
    pub fn hold_tooltips(
        &mut self,
        tooltips: &BTreeMap<String, Option<String>>,
        held: &BTreeSet<String>,
        pages: &BTreeSet<String>,
    ) {
        for sheet in &self.worksheets {
            let drawn = sheet.reach.contains(&Reach::Dashboard)
                || (sheet.reach.contains(&Reach::Tab) && pages.contains(&sheet.name));
            if !drawn || held.contains(&sheet.name) {
                continue;
            }
            let cause = match tooltips.get(&sheet.name) {
                Some(None) => continue,
                Some(Some(cause)) => cause.as_str(),
                None => "notRun",
            };
            *self
                .causes
                .entry(format!("{TOOLTIPS}:{cause}"))
                .or_default() += 1;
        }
    }
}

/// A construct's family: the text before its first `:` (`generated` for
/// `generated:GeneratedLatitude`).
#[must_use]
pub fn family(construct: &str) -> &str {
    construct.split_once(':').map_or(construct, |(f, _)| f)
}

/// Whether a workbook is wholly migrated.
///
/// `pages`: the worksheets the app draws on a page of their own, by name.
/// `plan`: every worksheet of the data plan with what keeps it from being planned (its blockers'
/// constructs, [`NO_QUERY`] when it is planned without generated DAX), empty when planned.
/// `unfinished`: the app's placeholders and omissions by construct, without the query modules of
/// the worksheets `plan` already holds back; `None` when no app was emitted.
#[must_use]
pub fn migrated(
    worksheets: Vec<AppWorksheet>,
    pages: &BTreeSet<String>,
    plan: &BTreeMap<String, Vec<String>>,
    unfinished: Option<&BTreeMap<String, usize>>,
) -> Migrated {
    let mut causes: BTreeMap<String, usize> = BTreeMap::new();
    let mut planned = 0;
    for sheet in &worksheets {
        let standalone = sheet.reach.contains(&Reach::Tab)
            && !sheet.reach.contains(&Reach::Dashboard)
            && !pages.contains(&sheet.name);
        if standalone {
            *causes.entry(STANDALONE_SHEET.to_owned()).or_default() += 1;
        }
        if sheet.reach.contains(&Reach::Tooltip) {
            *causes.entry(VIZ_IN_TOOLTIP.to_owned()).or_default() += 1;
        }
        match plan.get(&sheet.name) {
            Some(blockers) if blockers.is_empty() => planned += 1,
            Some(blockers) => {
                let families: BTreeSet<&str> = blockers.iter().map(|b| family(b)).collect();
                for f in families {
                    *causes.entry(f.to_owned()).or_default() += 1;
                }
            }
            // Held back as a standalone sheet already.
            None if standalone => {}
            None => *causes.entry(NOT_PLANNED.to_owned()).or_default() += 1,
        }
    }
    if worksheets.is_empty() {
        *causes.entry(NO_WORKSHEET.to_owned()).or_default() += 1;
    }
    let app_complete = match unfinished {
        None => {
            *causes.entry(NO_APP.to_owned()).or_default() += 1;
            false
        }
        Some(unfinished) => {
            let mut complete = true;
            for (construct, n) in unfinished.iter().filter(|(_, n)| **n > 0) {
                complete = false;
                *causes.entry(family(construct).to_owned()).or_default() += n;
            }
            complete
        }
    };
    Migrated {
        planned,
        plan_worksheets: plan.len(),
        plan_planned: plan.values().filter(|b| b.is_empty()).count(),
        app_complete,
        worksheets,
        causes,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sheet(name: &str, reach: &[Reach]) -> AppWorksheet {
        AppWorksheet {
            name: name.to_owned(),
            reach: reach.to_vec(),
        }
    }

    #[test]
    fn tooltips_hold_a_run_back_unless_something_else_holds_the_worksheet() {
        let plan = BTreeMap::from([
            ("A".to_owned(), vec![]),
            ("B".to_owned(), vec![]),
            ("C".to_owned(), vec![]),
            ("D".to_owned(), vec!["totals".to_owned()]),
        ]);
        let mut m = migrated(
            vec![
                sheet("A", &[Reach::Dashboard]),
                sheet("B", &[Reach::Dashboard]),
                sheet("C", &[Reach::Dashboard]),
                sheet("D", &[Reach::Dashboard]),
                sheet("Tab", &[Reach::Tab]),
            ],
            &BTreeSet::new(),
            &plan,
            Some(&BTreeMap::new()),
        );
        let tooltips = BTreeMap::from([
            ("A".to_owned(), None),
            ("B".to_owned(), Some("hoverMissed".to_owned())),
        ]);
        m.hold_tooltips(
            &tooltips,
            &BTreeSet::from(["D".to_owned()]),
            &BTreeSet::new(),
        );
        assert_eq!(
            m.causes,
            BTreeMap::from([
                ("standaloneSheet".to_owned(), 1),
                ("tooltips:hoverMissed".to_owned(), 1),
                ("tooltips:notRun".to_owned(), 1),
                ("totals".to_owned(), 1),
            ])
        );
    }

    #[test]
    fn a_worksheet_drawn_only_on_its_own_page_is_held_by_tooltips_not_compared() {
        let app = || vec![sheet("A", &[Reach::Dashboard]), sheet("Tab", &[Reach::Tab])];
        let plan = BTreeMap::from([("A".to_owned(), vec![]), ("Tab".to_owned(), vec![])]);
        let page = BTreeSet::from(["Tab".to_owned()]);
        let tooltips = BTreeMap::from([
            ("A".to_owned(), None),
            ("Tab".to_owned(), Some("noEvidence".to_owned())),
        ]);
        let mut m = migrated(app(), &page, &plan, Some(&BTreeMap::new()));
        assert!(m.wholly());
        m.hold_tooltips(&tooltips, &BTreeSet::new(), &page);
        assert!(!m.wholly());
        assert_eq!(m.sole_cause(), Some(("tooltips:noEvidence", 1)));

        // With no page it is held as a standalone sheet, and only so.
        let none = BTreeSet::new();
        let mut m = migrated(app(), &none, &plan, Some(&BTreeMap::new()));
        m.hold_tooltips(&tooltips, &BTreeSet::new(), &none);
        assert_eq!(m.sole_cause(), Some((STANDALONE_SHEET, 1)));
    }

    #[test]
    fn a_complete_app_with_every_app_worksheet_planned_is_wholly_migrated() {
        let plan = BTreeMap::from([
            ("A".to_owned(), vec![]),
            // Only a story shows it: the plan's, not the app's.
            ("Story only".to_owned(), vec!["totals".to_owned()]),
        ]);
        let m = migrated(
            vec![sheet("A", &[Reach::Dashboard, Reach::Tab])],
            &BTreeSet::new(),
            &plan,
            Some(&BTreeMap::new()),
        );
        assert!(m.wholly());
        assert!(!m.plan_wholly());
        assert_eq!((m.planned, m.plan_worksheets, m.plan_planned), (1, 2, 1));
    }

    #[test]
    fn a_worksheet_reached_only_as_a_tab_is_judged_on_its_page_when_the_app_has_one() {
        let app = || vec![sheet("A", &[Reach::Dashboard]), sheet("Tab", &[Reach::Tab])];
        let page = BTreeSet::from(["Tab".to_owned()]);
        let planned = BTreeMap::from([("A".to_owned(), vec![]), ("Tab".to_owned(), vec![])]);
        assert!(migrated(app(), &page, &planned, Some(&BTreeMap::new())).wholly());

        let blocked = BTreeMap::from([
            ("A".to_owned(), vec![]),
            ("Tab".to_owned(), vec!["totals".to_owned()]),
        ]);
        let m = migrated(app(), &page, &blocked, Some(&BTreeMap::new()));
        assert_eq!(m.sole_cause(), Some(("totals", 1)));

        // Its page's placeholders are the app's.
        let unfinished = BTreeMap::from([("legend".to_owned(), 2)]);
        let m = migrated(app(), &page, &planned, Some(&unfinished));
        assert_eq!(m.sole_cause(), Some(("legend", 2)));

        // Not in the plan: not planned.
        let dashboards = BTreeMap::from([("A".to_owned(), vec![])]);
        let m = migrated(app(), &page, &dashboards, Some(&BTreeMap::new()));
        assert_eq!(m.sole_cause(), Some((NOT_PLANNED, 1)));

        // An app with no page for it (one emitted before tabs were drawn), planned or not.
        let none = BTreeSet::new();
        let m = migrated(app(), &none, &planned, Some(&BTreeMap::new()));
        assert_eq!(m.sole_cause(), Some((STANDALONE_SHEET, 1)));
        let m = migrated(app(), &none, &dashboards, Some(&BTreeMap::new()));
        assert_eq!(m.sole_cause(), Some((STANDALONE_SHEET, 1)));
    }

    #[test]
    fn each_cause_counts_and_the_sole_one_is_named() {
        let plan = BTreeMap::from([
            ("A".to_owned(), vec![]),
            (
                "B".to_owned(),
                vec![
                    "generated:GeneratedLatitude".to_owned(),
                    "generated:GeneratedLongitude".to_owned(),
                ],
            ),
        ]);
        let m = migrated(
            vec![
                sheet("A", &[Reach::Dashboard]),
                sheet("B", &[Reach::Dashboard]),
            ],
            &BTreeSet::new(),
            &plan,
            Some(&BTreeMap::new()),
        );
        assert_eq!(m.sole_cause(), Some(("generated", 1)));
        assert!(m.app_complete);

        let unfinished = BTreeMap::from([("totals".to_owned(), 3), ("legend".to_owned(), 0)]);
        let m = migrated(
            vec![sheet("A", &[Reach::Dashboard])],
            &BTreeSet::new(),
            &plan,
            Some(&unfinished),
        );
        assert_eq!(m.sole_cause(), Some(("totals", 3)));
        assert!(!m.app_complete && !m.plan_wholly());

        let m = migrated(
            vec![
                sheet("A", &[Reach::Dashboard, Reach::Tooltip]),
                sheet("Tab", &[Reach::Tab]),
            ],
            &BTreeSet::new(),
            &plan,
            None,
        );
        assert_eq!(
            m.causes,
            BTreeMap::from([
                (NO_APP.to_owned(), 1),
                (STANDALONE_SHEET.to_owned(), 1),
                (VIZ_IN_TOOLTIP.to_owned(), 1),
            ])
        );
        assert!(m.sole_cause().is_none());

        let m = migrated(
            Vec::new(),
            &BTreeSet::new(),
            &BTreeMap::new(),
            Some(&BTreeMap::new()),
        );
        assert_eq!(m.sole_cause(), Some((NO_WORKSHEET, 1)));
    }
}
