use std::{
    cell::OnceCell,
    collections::{BTreeMap, BTreeSet},
};

use rfm_ir::{
    app::{QueryModule, ZoneRender},
    gates::ReportVisualOutcome as Outcome,
};

use crate::{
    Entry,
    comparison::values::{capture_hold, known_window},
    inventory::{Page as SavedPage, Visual as SavedVisual},
    produce::BindingRefusal,
};

use super::{
    super::{Page, State, Visual},
    *,
};

#[cfg(test)]
mod tests;

pub(super) fn unique<T>(items: impl IntoIterator<Item = T>) -> Result<T, Reason> {
    let mut items = items.into_iter();
    let first = items.next().ok_or(Reason::Unbound)?;
    if items.next().is_some() {
        Err(Reason::AmbiguousResult)
    } else {
        Ok(first)
    }
}

fn roll_up(visuals: impl Iterator<Item = Outcome>, incomplete: bool) -> RollUp {
    let mut seen = 0;
    let mut matched = 0;
    for outcome in visuals {
        seen += 1;
        match outcome {
            Outcome::ProducedValuesFailed => return RollUp::Failed,
            Outcome::ProducedValuesMatched => matched += 1,
            _ => {}
        }
    }
    if matched == 0 {
        RollUp::NotCompared
    } else if matched == seen && !incomplete {
        RollUp::Matched
    } else {
        RollUp::PartiallyCompared
    }
}

impl ComparisonProject {
    /// Open an immutable local project through the existing reader and producer.
    /// The local content key is a read consistency check, not live revision evidence.
    ///
    /// # Errors
    /// If either reader cannot open the project or the producer identifies different inputs.
    pub fn open(root: &Path, entry: Entry<'_>) -> Result<Self, OpenError> {
        Self::open_checked(root, entry, || {})
    }

    fn open_checked(
        root: &Path,
        entry: Entry<'_>,
        after_production: impl FnOnce(),
    ) -> Result<Self, OpenError> {
        let (inventory, definition) = crate::read::inspect_definition(root, entry)?;
        let production = produce::open(root, entry)?;
        after_production();
        let fingerprint = inventory.source.content_key.to_string();
        Self::check_project(&fingerprint, &production.app_input.app.package, || {
            let (after, after_definition) = crate::read::inspect_definition(root, entry)?;
            Ok(after.source.content_key == inventory.source.content_key
                && definition.iter().eq(after_definition.iter()))
        })?;
        Ok(Self {
            inventory,
            production,
            definition,
        })
    }

    /// The exact relative paths and bytes opened by the comparison reader.
    pub fn definition_parts(&self) -> impl Iterator<Item = (&str, &[u8])> {
        self.definition
            .iter()
            .map(|(path, bytes)| (path.as_str(), &**bytes))
    }

    /// All pages declared by the selected definition, independent of evidence.
    pub fn pages(&self) -> impl Iterator<Item = &SavedPage> {
        self.inventory.pages.iter()
    }

    /// The non-key projections declared by the producer for a bound visual.
    pub fn measures(&self, page: &str, visual: &str) -> impl Iterator<Item = String> {
        self.production
            .bindings
            .lookup(page, visual)
            .ok()
            .into_iter()
            .flat_map(|binding| binding.columns.iter())
            .filter_map(result::measure_id)
    }

    fn check_project(
        fingerprint: &str,
        package: &str,
        still_current: impl FnOnce() -> Result<bool, OpenError>,
    ) -> Result<(), OpenError> {
        if package != format!("power-bi-{}", &fingerprint[..12]) || !still_current()? {
            return Err(OpenError::ProjectChanged);
        }
        Ok(())
    }

    /// Reconcile scope and judge the supplied evidence at the caller's verified settings.
    /// Only a bound static module at a verified revision can be requested. Unproved state
    /// holds values after any verified engine failure is accounted for.
    pub fn compare(
        &self,
        evidence: Evidence<'_>,
        settings: Settings<'_>,
        query: &mut impl QueryBoundary,
    ) -> ReportComparison {
        self.compare_inner(evidence, Some(settings), query)
    }

    /// Reconcile local scope and binding without establishing any published revision.
    /// The boundary must not run a query; no reply can enable a value verdict here.
    pub fn compare_offline(
        &self,
        evidence: Evidence<'_>,
        query: &mut impl QueryBoundary,
    ) -> ReportComparison {
        self.compare_inner(evidence, None, query)
    }

    fn compare_inner(
        &self,
        evidence: Evidence<'_>,
        settings: Option<Settings<'_>>,
        query: &mut impl QueryBoundary,
    ) -> ReportComparison {
        let revision_matches = match evidence {
            Evidence::Capture(capture) => settings.is_some_and(|settings| {
                capture.report_id() == settings.report_id
                    && capture.report_revision() == settings.report_revision
                    && capture.model_id() == settings.model_id
                    && capture.model_revision() == settings.model_revision
                    && capture.data_epoch() == settings.data_epoch
            }),
            _ => true,
        };
        let captured = match evidence {
            Evidence::Capture(capture) => capture.pages(),
            _ => &[],
        };
        let extra_pages: Vec<_> = captured
            .iter()
            .filter(|p| {
                !self
                    .inventory
                    .pages
                    .iter()
                    .any(|local| local.name.as_deref() == Some(p.id()))
            })
            .map(|p| p.id().to_owned())
            .collect();
        let pages: Vec<_> = self
            .inventory
            .pages
            .iter()
            .map(|page| {
                let id = page.name.as_deref().unwrap_or("");
                let page_is_unique = !id.is_empty()
                    && self
                        .inventory
                        .pages
                        .iter()
                        .filter(|p| p.name.as_deref() == Some(id))
                        .count()
                        == 1;
                let bound = captured.iter().find(|p| p.id() == id);
                let mut ids = BTreeMap::new();
                let mut groups = BTreeMap::new();
                for visual in page.visuals.iter() {
                    if let Some(name) = visual.name.as_deref() {
                        *ids.entry(name).or_insert(0_u32) += 1;
                        if visual.is_group {
                            groups
                                .entry(name)
                                .and_modify(|group| *group = None)
                                .or_insert(Some(visual));
                        }
                    }
                }
                let mut out = PageResult {
                    id: id.into(),
                    missing: bound.is_none(),
                    ambiguous: !id.is_empty() && !page_is_unique,
                    excluded: vec![],
                    extra_visuals: vec![],
                    visuals: vec![],
                    outcome: RollUp::NotCompared,
                };
                if let Some(bound) = bound {
                    out.extra_visuals = bound
                        .visuals()
                        .iter()
                        .filter(|v| {
                            !ids.contains_key(v.id())
                                && !matches!(v.kind(), "group" | "visualGroup")
                        })
                        .map(|v| v.id().to_owned())
                        .collect();
                }
                let expected = settings.and_then(|s| {
                    state::expected(&self.inventory, page, &self.production.bindings, s)
                });
                let clock = OnceCell::new();
                for source in page.visuals.iter() {
                    let name = source.name.as_deref().unwrap_or("");
                    if let Some(reason) = exclusion(page, source, &groups) {
                        out.excluded.push((name.into(), reason));
                        continue;
                    }
                    let visual = if id.is_empty() || name.is_empty() {
                        VisualResult::hold(name, Reason::Unbound)
                    } else if !page_is_unique || ids.get(name).copied().unwrap_or(0) > 1 {
                        VisualResult::hold(name, Reason::AmbiguousResult)
                    } else if !page.status.read || page.width.zip(page.height).is_none() {
                        VisualResult::refused(name, "notProduced")
                    } else {
                        self.compare_visual(
                            id,
                            source,
                            settings,
                            EvidenceView {
                                evidence,
                                revision_matches,
                                bound,
                                expected: expected.as_ref(),
                                clock: &clock,
                            },
                            query,
                        )
                    };
                    out.visuals.push(visual);
                }
                let incomplete = !page_is_unique
                    || (out.missing && !out.visuals.is_empty())
                    || !out.extra_visuals.is_empty();
                out.outcome = roll_up(out.visuals.iter().map(|v| v.values.outcome), incomplete);
                out
            })
            .collect();
        let incomplete = !extra_pages.is_empty()
            || pages.iter().any(|p| {
                (p.missing && !p.visuals.is_empty())
                    || p.ambiguous
                    || !p.extra_visuals.is_empty()
                    || p.id.is_empty()
            });
        let outcome = roll_up(
            pages
                .iter()
                .flat_map(|p| p.visuals.iter().map(|v| v.values.outcome)),
            incomplete,
        );
        ReportComparison {
            pages,
            extra_pages,
            outcome,
        }
    }

    fn compare_visual<'a>(
        &'a self,
        page: &str,
        source: &SavedVisual,
        settings: Option<Settings<'_>>,
        view: EvidenceView<'a>,
        query: &mut impl QueryBoundary,
    ) -> VisualResult {
        let id = source.name.as_deref().unwrap_or("");
        if source.facts.has_root_group {
            return VisualResult::refused(id, "visualGroup");
        }
        let zone = match self.zone(page, id) {
            Ok(zone) => zone,
            Err(reason) => return VisualResult::hold(id, reason),
        };
        if let ZoneRender::Placeholder { label, .. } = zone {
            let code = label
                .split_once(": ")
                .map_or(label.as_str(), |(code, _)| code);
            return VisualResult::refused(id, code);
        }
        // This is a local visual schema check, not the caller's report/model revision check.
        if self.inventory.counts.unpublished_revision_files != 0 {
            return VisualResult::hold(id, Reason::UnpublishedRevision);
        }
        if let Some(reason) = settings.and_then(|s| s.revision.hold()) {
            return VisualResult::hold(id, reason);
        }
        let app = match self.bind(page, id, source, zone) {
            Ok(app) => app,
            Err(reason) => return VisualResult::hold(id, reason),
        };
        let reply = query.app(app);
        let Some(settings) = settings else {
            return VisualResult::hold(id, Reason::QueryNotRun);
        };
        let no_reduction = settings.no_reduction.contains(&(page, id));
        result::decide(
            app.binding,
            || {
                view.bind(source, id, |expected| {
                    view.clock
                        .get_or_init(|| state::PageClock::new(&self.inventory, &expected.state))
                        .as_ref()
                        .is_some_and(|clock| clock.allows(app.binding))
                })
            },
            reply,
            no_reduction,
            query,
        )
    }

    fn zone(&self, page: &str, visual: &str) -> Result<&ZoneRender, Reason> {
        if page.is_empty() || visual.is_empty() {
            return Err(Reason::Unbound);
        }
        let dashboard = unique(
            self.production
                .app_input
                .dashboards
                .iter()
                .filter(|d| d.id.kind() == "dash" && d.id.segments().eq([page])),
        )?;
        unique(
            dashboard
                .zones
                .iter()
                .filter(|z| {
                    let mut path = z.zone.segments();
                    z.zone.kind() == "zone"
                        && path.next().as_deref() == Some(page)
                        && path.next().as_deref() == Some(visual)
                        && path.next().is_some()
                        && path.next().is_none()
                })
                .map(|z| &z.content),
        )
    }

    fn bind(
        &self,
        page: &str,
        id: &str,
        source: &SavedVisual,
        zone: &ZoneRender,
    ) -> Result<AppRequest<'_>, Reason> {
        let binding = self.production.bindings.lookup(page, id).map_err(|why| {
            if why == BindingRefusal::Ambiguous {
                Reason::AmbiguousResult
            } else {
                Reason::Unbound
            }
        })?;
        let ZoneRender::Sheet { sheet, .. } = zone else {
            return Err(Reason::Unbound);
        };
        if *sheet != binding.sheet || source.visual_type.as_deref() != Some(&binding.visual_type) {
            return Err(Reason::Unbound);
        }
        let app = &self.production.app_input;
        let sheet = unique(app.sheets.iter().filter(|s| s.id == *sheet))?;
        let module = unique(app.queries.iter().filter(|q| q.name == sheet.query))?;
        if module.sheet != sheet.id || module.name != binding.query || !sheet.blockers.is_empty() {
            return Err(Reason::Unbound);
        }
        if !app.inputs.is_empty()
            || !app.actions.is_empty()
            || !app.selections.is_empty()
            || !app.requests.is_empty()
            || !app.fused.is_empty()
        {
            return Err(Reason::UnsupportedState);
        }
        static_request(module, binding)
    }
}

fn static_request<'a>(
    module: &'a QueryModule,
    binding: &'a VisualBinding,
) -> Result<AppRequest<'a>, Reason> {
    let dax = module
        .dax
        .as_deref()
        .filter(|dax| !dax.is_empty() && module.module.is_none() && module.remainder.is_none())
        .ok_or(Reason::UnsupportedState)?;
    if module
        .fields
        .iter()
        .map(|f| f.column.as_str())
        .ne(binding.columns.iter().map(|c| c.result_column.as_str()))
    {
        return Err(Reason::Unbound);
    }
    Ok(AppRequest { binding, dax })
}

struct EvidenceView<'a> {
    evidence: Evidence<'a>,
    revision_matches: bool,
    bound: Option<&'a Page>,
    expected: Option<&'a state::ExpectedState>,
    clock: &'a OnceCell<Option<state::PageClock<'a>>>,
}

impl<'a> EvidenceView<'a> {
    fn bind(
        &self,
        source: &SavedVisual,
        id: &str,
        clock_safe: impl FnOnce(&'a state::ExpectedState) -> bool,
    ) -> Result<(&'a Visual, &'a State), Reason> {
        if !self.revision_matches {
            return Err(Reason::RevisionMismatch);
        }
        let page = self.bound.ok_or(match self.evidence {
            Evidence::Invalid => Reason::CaptureFailed,
            _ => Reason::NoRecord,
        })?;
        let visual = unique(page.visuals().iter().filter(|v| v.id() == id)).map_err(|why| {
            if why == Reason::Unbound {
                Reason::NoRecord
            } else {
                why
            }
        })?;
        if visual.record.reason == Some(Reason::CaptureFailed) {
            return Err(Reason::CaptureFailed);
        }
        let expected = self.expected.ok_or(Reason::UnsupportedState)?;
        if !clock_safe(expected) {
            return Err(Reason::ClockDependent);
        }
        if source.visual_type.as_deref() != Some(visual.kind()) {
            return Err(Reason::Unbound);
        }
        let state = page.certified_state().ok_or(Reason::UnsupportedState)?;
        if expected.key != page.state_key() {
            return Err(Reason::UnsupportedState);
        }
        if source.query.as_ref().and_then(|query| query.default_sort) == Some(true)
            && capture_hold(visual).is_none()
            && !known_window(visual)
            && !visual
                .record
                .window
                .as_ref()
                .is_some_and(|window| window.below_request_limit())
        {
            return Err(Reason::CompletenessUndecided);
        }
        Ok((visual, state))
    }
}

fn exclusion(
    page: &SavedPage,
    source: &SavedVisual,
    groups: &BTreeMap<&str, Option<&SavedVisual>>,
) -> Option<Exclusion> {
    if source.is_group {
        return Some(Exclusion::Group);
    }
    if page.visibility.as_deref() == Some("HiddenInViewMode") || source.hidden == Some(true) {
        return Some(Exclusion::Hidden);
    }
    if hidden_ancestor(source.parent.as_deref(), |id| {
        groups.get(id).copied().flatten()
    }) {
        return Some(Exclusion::Hidden);
    }
    if page.kind.as_deref() == Some("Tooltip")
        || page
            .binding
            .as_ref()
            .is_some_and(|b| b.kind.as_str() == "Tooltip")
    {
        return Some(Exclusion::Tooltip);
    }
    matches!(
        source.visual_type.as_deref(),
        Some(
            "shape"
                | "image"
                | "textbox"
                | "pageNavigator"
                | "bookmarkNavigator"
                | "actionButton"
                | "slicer"
                | "advancedSlicerVisual"
        )
    )
    .then_some(Exclusion::NonData)
}

fn hidden_ancestor<'a>(
    mut parent: Option<&'a str>,
    mut lookup: impl FnMut(&'a str) -> Option<&'a SavedVisual>,
) -> bool {
    let mut visited = BTreeSet::new();
    while let Some(id) = parent {
        if !visited.insert(id) {
            break;
        }
        let Some(group) = lookup(id) else {
            break;
        };
        if group.hidden == Some(true) {
            return true;
        }
        parent = group.parent.as_deref();
    }
    false
}
