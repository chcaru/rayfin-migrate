use std::path::Path;

use rfm_ir::{DiagnosticCode, NodeKind};

use crate::budget::{At, Budget, Index};
use crate::decode::{Decoder, Parsed, Scan, Use, location, scan};
use crate::error::Reason;
use crate::inventory::{
    ActionKind, Bookmark, BookmarkOptions, BookmarkOrder, Content, Disposition, ExcludedPart,
    Filter, Ignore, Inventory, InventoryCounts, Page, Raster, RasterMediaType, Report, Resource,
    Visual,
};
use crate::json::Json;
use crate::order::{self, Named, Names};
use crate::project::{DirectoryParts, Document, Reader, Selected, schema_revisions};
use crate::report_json::{self, PageOrder};
use crate::{Bound, Entry, Error, Limit, Limits, List, Project, Text, model, visual};

#[cfg(test)]
#[path = "read/budget_tests.rs"]
mod budget_tests;

#[cfg(test)]
#[path = "read/reference_units.rs"]
mod reference_units;

const PAGES: &[&str] = schema_revisions!("pagesMetadata", "1.1.0", "1.0.0");
const PAGE: &[&str] = schema_revisions!("page", "2.1.0", "1.4.0", "2.0.0");
const VISUAL: &[&str] = schema_revisions!(
    "visualContainer",
    "2.13.0",
    "2.1.0",
    "2.2.0",
    "2.3.0",
    "2.4.0",
    "2.8.0",
    "2.9.0",
    "2.10.0",
    "2.11.0",
    "2.12.0",
);
const UNPUBLISHED_VISUAL: &str = schema_revisions!("visualContainer", "2.14.0")[0];
const BOOKMARKS: &[&str] = schema_revisions!("bookmarksMetadata", "1.0.0");
const BOOKMARK: &[&str] = schema_revisions!("bookmark", "2.1.0", "1.4.0");
const EXTENSION: &[&str] = schema_revisions!("reportExtension", "1.0.0");

/// Reads the report inventory and the supported parts of its local TMDL model.
///
/// # Errors
///
/// A coded error describes an unusable report layout or root, or exhaustion of
/// the shared budget. Recoverable refusals appear in the inventory.
pub fn open_inventory(root: &Path, entry: Entry<'_>) -> Result<Inventory, Error> {
    open_inventory_with(root, entry, Limits::default())
}

/// Like [`open_inventory`], with caller-supplied limits.
///
/// # Errors
///
/// See [`open_inventory`].
pub fn open_inventory_with(
    root: &Path,
    entry: Entry<'_>,
    limits: Limits,
) -> Result<Inventory, Error> {
    inspect(root, entry, limits, false)
}

pub(crate) fn inspect(
    root: &Path,
    entry: Entry<'_>,
    limits: Limits,
    collect_facts: bool,
) -> Result<Inventory, Error> {
    Inspection {
        reader: Reader::new(root, limits)?,
        scan: Scan::default(),
        collect_facts,
    }
    .read(entry)
}

pub(crate) fn inspect_definition(
    root: &Path,
    entry: Entry<'_>,
) -> Result<(Inventory, crate::budget::Index<crate::budget::Buffer>), Error> {
    Inspection {
        reader: Reader::new(root, Limits::default())?,
        scan: Scan::default(),
        collect_facts: true,
    }
    .read_definition(entry)
}

struct Inspection<'a> {
    reader: Reader<'a>,
    scan: Scan,
    collect_facts: bool,
}

struct PageEntry {
    page: Page,
    visuals: Names,
    rank: Option<usize>,
}

impl Named for PageEntry {
    fn name(&self) -> Option<&Text> {
        self.page.name.as_ref()
    }
    fn disposition(&mut self) -> &mut Disposition {
        &mut self.page.status
    }
}

impl Inspection<'_> {
    fn read_definition(
        mut self,
        entry: Entry<'_>,
    ) -> Result<(Inventory, Index<crate::budget::Buffer>), Error> {
        self.reader.definition.get_or_insert_with(Default::default);
        let inventory = self.read(entry)?;
        if self.reader.definition_changed {
            return Err(Reason::Unavailable.into());
        }
        Ok((inventory, self.reader.definition.unwrap_or_default()))
    }

    fn read(&mut self, entry: Entry<'_>) -> Result<Inventory, Error> {
        let Selected {
            report,
            model,
            shortcut,
            pointer,
            version,
            definition,
        } = self.reader.select(entry)?;
        if let Some(shortcut) = shortcut {
            self.header(&shortcut, report_json::shortcut)?;
        }

        self.header(&pointer, report_json::pointer)?;
        self.header(&version, |d, node| {
            d.classify(node, "", &["$schema", "version"], &[], &[])
        })?;
        let (report_data, report_status) = self.scan(&definition, report_json::report)?;
        let mut report_data = report_data.unwrap_or_default();
        let mut counts = InventoryCounts::default();
        let dir = self.reader.child(&report, "definition")?;
        self.siblings(
            &report,
            &["definition", "definition.pbir", "StaticResources"],
        )?;
        self.siblings(
            &dir,
            &[
                "report.json",
                "version.json",
                "pages",
                "bookmarks",
                "reportExtensions.json",
            ],
        )?;

        let custom = self.custom_types(&report_data)?;
        let page_dir = self.reader.child(&dir, "pages")?;
        let pages_doc = self.reader.child(&page_dir, "pages.json")?;
        let page_order = self
            .optional(&pages_doc, PAGES, report_json::page_order)?
            .unwrap_or_default();
        let mut entries = self.pages(&page_dir, &custom)?;
        if entries.is_empty() {
            return Err(self
                .reader
                .part_error(&page_dir, Reason::Unavailable, At::START, ""));
        }
        let page_names = order::unique(&self.reader.budget, &mut self.scan, &mut entries)?;
        let opening_page =
            self.apply_page_order(&mut entries, &page_names, page_order, &pages_doc)?;

        let bookmarks_dir = self.reader.child(&dir, "bookmarks")?;
        let order_doc = self.reader.child(&bookmarks_dir, "bookmarks.json")?;
        let bookmark_order = self
            .optional(&order_doc, BOOKMARKS, report_json::bookmark_order)?
            .unwrap_or_default();
        let mut bookmarks = self.bookmarks(&bookmarks_dir)?;
        let bookmark_names = order::unique(&self.reader.budget, &mut self.scan, &mut bookmarks)?;
        self.bookmark_references(&entries, &page_names, &mut bookmarks)?;
        self.action_references(&mut entries, &page_names, &bookmark_names)?;
        self.sort_bookmarks(&mut bookmarks, &bookmark_order, &bookmark_names, &order_doc)?;

        let extension = self.reader.child(&dir, "reportExtensions.json")?;
        let (extensions, extension_refusal) =
            self.optional_with_refusal(&extension, EXTENSION, |d, node| {
                d.data(|d| report_json::extensions(d, node))
            })?;
        let mut extensions = extensions.unwrap_or_default();
        self.reader.budget.sort(
            &mut extensions,
            |m| m.entity.len() + m.name.len(),
            |a, b| (&a.entity, &a.name).cmp(&(&b.entity, &b.name)),
        )?;
        counts.measures = extensions.len() as u64;
        self.assets(&report, &mut report_data, &mut entries)?;
        let catalog = model::inspect(&mut self.reader, &mut self.scan, &model, &mut counts)?;
        self.reader.rejected_paths(|path| {
            self.scan.coverage.unscanned += 1;
            self.scan
                .exclude(&self.reader.budget, path, None, Some(Reason::UnsafePath))
        })?;

        let b = &self.reader.budget;
        for resource in b.visits(report_data.resources.iter()) {
            counts.not_read += u64::from(!resource?.status.read);
        }
        for theme in b.visits(report_data.themes.iter()) {
            counts.not_read += u64::from(!theme?.status.read);
        }
        b.sort(
            &mut entries,
            |p| {
                order::width(p.page.name.as_ref())
                    + order::width(p.page.display_name.as_ref())
                    + order::document_name(&p.page.status).len()
            },
            |a, b| {
                let rank = |e: &PageEntry| e.rank.unwrap_or(usize::MAX);
                rank(a)
                    .cmp(&rank(b))
                    .then_with(|| a.page.display_name.cmp(&b.page.display_name))
                    .then_with(|| a.page.name.cmp(&b.page.name))
                    .then_with(|| {
                        order::document_name(&a.page.status)
                            .cmp(order::document_name(&b.page.status))
                    })
            },
        )?;
        let opening_page = if opening_page.fallback {
            let mut first = None;
            for page in b.visits(entries.iter()) {
                if let Some(name) = &page?.page.name
                    && order::lookup(b, &page_names, name)?.is_some()
                {
                    first = Some(name.clone());
                    break;
                }
            }
            first
        } else {
            opening_page.name
        };
        let binder = model::Binder::new(
            b,
            &model,
            catalog.as_ref(),
            &extensions,
            extension_refusal.as_ref(),
        )?;
        let report_filters = binder.filters(
            &mut self.scan,
            &report_status.position,
            &mut report_data.filters,
            report_data
                .filter_blocker
                .clone()
                .or_else(|| report_status.refused_by.clone()),
        )?;
        count_refused_filters(b, &report_data.filters, &mut counts)?;
        let mut pages = List::default();
        for page in b.visits(entries) {
            let mut page = page?.page;
            let page_filters = binder.filters(
                &mut self.scan,
                &page.status.position,
                &mut page.filters,
                page.filter_blocker.clone(),
            )?;
            count_refused_filters(b, &page.filters, &mut counts)?;
            if page.status.read {
                counts.pages += 1;
            } else {
                counts.not_read += 1;
            }
            for v in b.visits(page.visuals.iter_mut()) {
                let v = v?;
                binder.visual(
                    &mut self.scan,
                    report_filters.as_ref().or(page_filters.as_ref()),
                    v,
                )?;
                count_refused_filters(b, &v.filters, &mut counts)?;
                if matches!(v.content, Some(Content::Undecided(_))) {
                    counts.undecided += 1;
                }
                if !v.status.read {
                    counts.not_read += 1;
                } else if v.group_mode.is_some() {
                    counts.groups += 1;
                } else {
                    counts.visuals += 1;
                }
            }
            b.list_push(&mut pages, page)?;
        }
        crate::slicer::block_queries(b, &mut pages)?;
        for bookmark in b.visits(bookmarks.iter()) {
            if bookmark?.status.read {
                counts.bookmarks += 1;
            } else {
                counts.not_read += 1;
            }
        }
        if !report_status.read {
            counts.not_read += 1;
        }
        self.scan.coverage.complete = self.scan.coverage.unscanned == 0;
        let content_key = self.reader.content_key()?;
        let Scan {
            coverage,
            diagnostics,
            counts: diagnostic_counts,
            limits: limit_refusals,
            excluded: excluded_parts,
            #[cfg(test)]
            part_units,
        } = std::mem::take(&mut self.scan);
        counts.unpublished_revision_files =
            diagnostic_counts.0[Reason::UnpublishedRevision.index()];
        #[cfg(test)]
        {
            self.scan.part_units = part_units;
        }
        Ok(Inventory {
            source: Project {
                report,
                model,
                content_key,
            },
            report: report_data,
            report_status,
            model: catalog,
            pages,
            opening_page,
            bookmarks,
            bookmark_order,
            extensions,
            counts,
            coverage,
            excluded_parts,
            diagnostics,
            diagnostic_counts,
            limit_refusals,
        })
    }

    fn scan<T>(
        &mut self,
        part: &Document,
        run: impl FnOnce(&mut Decoder<'_>, &Json) -> Parsed<T>,
    ) -> Result<(Option<T>, Disposition), Error> {
        scan(&self.reader.budget, &mut self.scan, part, run)
    }

    fn header(
        &mut self,
        part: &Document,
        run: impl FnOnce(&mut Decoder<'_>, &Json) -> Parsed<()>,
    ) -> Result<(), Error> {
        let (_, status) = self.scan(part, run)?;
        self.remember_refusal(status)
    }

    fn custom_types(&self, report: &Report) -> Result<Index<()>, Error> {
        let b = &self.reader.budget;
        let mut index = Index::default();
        for name in b.visits(report.custom_visuals.iter()) {
            index.insert(b, name?.clone(), ())?;
        }
        Ok(index)
    }

    fn optional<T>(
        &mut self,
        path: &Text,
        schema: &[&str],
        decode: impl FnOnce(&mut Decoder<'_>, &Json) -> Parsed<T>,
    ) -> Result<Option<T>, Error> {
        self.optional_with_refusal(path, schema, decode)
            .map(|(value, _)| value)
    }

    fn optional_with_refusal<T>(
        &mut self,
        path: &Text,
        schema: &[&str],
        decode: impl FnOnce(&mut Decoder<'_>, &Json) -> Parsed<T>,
    ) -> Result<(Option<T>, Option<DiagnosticCode>), Error> {
        let (value, status) = match self.reader.meta(path) {
            Ok(None) => return Ok((None, None)),
            Ok(Some(_)) => match self.reader.read_pinned(path.clone(), schema, None) {
                Ok(document) => self.scan(&document, decode)?,
                Err(e) => (None, self.scan.unopened(&self.reader, path, e)?),
            },
            Err(e) => (None, self.scan.unopened(&self.reader, path, e)?),
        };
        let refusal = status.refused_by.clone();
        self.remember_refusal(status)?;
        Ok((value, refusal))
    }

    fn remember_refusal(&mut self, status: Disposition) -> Result<(), Error> {
        if !status.read {
            self.reader.budget.list_push(
                &mut self.scan.excluded,
                ExcludedPart {
                    position: status.position,
                    ignored_by: None,
                    refused_by: status.refused_by,
                },
            )?;
        }
        Ok(())
    }

    fn siblings(&mut self, dir: &str, selected: &[&str]) -> Result<(), Error> {
        let names = self.reader.names(dir, DirectoryParts::FixedNames)?;
        for entry in names.iter() {
            self.reader.budget.step(1)?;
            let (name, ()) = entry;
            if selected.contains(&name.as_str()) {
                continue;
            }
            let path = self.reader.child(dir, name)?;
            self.other_part(&path, name)?;
        }
        Ok(())
    }

    fn other_part(&mut self, path: &str, name: &str) -> Result<(), Error> {
        let rule = if matches!(name, "mobile.json" | "mobileState.json") {
            Some(Ignore::MobileLayout)
        } else if matches!(
            name,
            ".pbi" | ".platform" | "diagramLayout.json" | "DAXQueries" | "TMDLScripts"
        ) || name.ends_with(".pbir")
        {
            Some(Ignore::EditorState)
        } else if name == "CustomVisuals" {
            Some(Ignore::UnusedPayload)
        } else {
            self.scan.coverage.unscanned += 1;
            None
        };
        self.scan.exclude(
            &self.reader.budget,
            path,
            rule,
            rule.is_none().then_some(Reason::Unhandled),
        )
    }

    fn pages(&mut self, dir: &str, custom: &Index<()>) -> Result<List<PageEntry>, Error> {
        let mut pages = List::default();
        let names = self.reader.names(dir, DirectoryParts::Containers)?;
        for (name, ()) in names.iter() {
            self.reader.budget.step(1)?;
            if name.as_str() == "pages.json" {
                continue;
            }
            let folder = self.reader.child(dir, name)?;
            let path = self.reader.child(&folder, "page.json")?;
            let mut page = empty_page(&self.reader.budget, &path)?;
            let mut visual_names = Names::default();
            match self.reader.meta(&folder) {
                Ok(Some(meta)) if meta.is_dir() => {
                    match self.reader.read_pinned(path.clone(), PAGE, None) {
                        Ok(document) => {
                            page.status = self
                                .scan(&document, |d, node| report_json::page(d, node, &mut page))?
                                .1;
                        }
                        Err(e) => page.status = self.scan.unopened(&self.reader, &path, e)?,
                    }
                    if let Some(name) = &page.name {
                        page.id = self
                            .reader
                            .budget
                            .node(NodeKind::new("pbi-page"), &[name])?;
                    }
                    self.siblings(&folder, &["page.json", "visuals"])?;
                    let dir = self.reader.child(&folder, "visuals")?;
                    page.visuals = self.visuals(&dir, page.name.as_ref(), custom)?;
                    visual_names = order::visuals(
                        &self.reader.budget,
                        &mut self.scan,
                        &mut page.visuals,
                        &mut page.interactions,
                        &mut page.status,
                    )?;
                }
                Err(e) => page.status = self.scan.unopened(&self.reader, &folder, e)?,
                Ok(_) => {
                    self.other_part(&folder, name)?;
                    continue;
                }
            }
            self.reader.budget.list_push(
                &mut pages,
                PageEntry {
                    page,
                    visuals: visual_names,
                    rank: None,
                },
            )?;
        }
        Ok(pages)
    }

    fn visuals(
        &mut self,
        dir: &str,
        page: Option<&Text>,
        custom: &Index<()>,
    ) -> Result<List<Visual>, Error> {
        let mut out = List::default();
        let names = self.reader.names(dir, DirectoryParts::Containers)?;
        for (name, ()) in names.iter() {
            self.reader.budget.step(1)?;
            let folder = self.reader.child(dir, name)?;
            let path = self.reader.child(&folder, "visual.json")?;
            let mut v = empty_visual(&self.reader.budget, &path)?;
            match self.reader.meta(&folder) {
                Ok(Some(meta)) if meta.is_dir() => {
                    match self
                        .reader
                        .read_visual_pinned(path.clone(), VISUAL, UNPUBLISHED_VISUAL)
                    {
                        Ok((document, unpublished)) => {
                            if let Some(at) = unpublished {
                                let b = &self.reader.budget;
                                let part = b.document(&path)?.ok_or(Reason::UnsafePath)?;
                                let pos = b.location(&part, at, "/$schema")?;
                                self.scan
                                    .issue(b, Reason::UnpublishedRevision, &pos, false)?;
                            }
                            v.status = self
                                .scan(&document, |d, node| visual::decode(d, node, &mut v, custom))?
                                .1;
                            if self.collect_facts && v.status.read {
                                v.facts = crate::facts::read(&self.reader.budget, &document.json)?;
                            }
                        }
                        Err(e) => v.status = self.scan.unopened(&self.reader, &path, e)?,
                    }
                    if let (Some(page), Some(name)) = (page, v.name.as_ref()) {
                        v.id = self
                            .reader
                            .budget
                            .node(NodeKind::new("pbi-visual"), &[page, name])?;
                    }
                    self.siblings(&folder, &["visual.json"])?;
                }
                Err(e) => v.status = self.scan.unopened(&self.reader, &folder, e)?,
                Ok(_) => {
                    self.other_part(&folder, name)?;
                    continue;
                }
            }
            self.reader.budget.list_push(&mut out, v)?;
        }
        Ok(out)
    }

    fn apply_page_order(
        &mut self,
        pages: &mut List<PageEntry>,
        names: &Names,
        order: PageOrder,
        file: &str,
    ) -> Result<OpeningPage, Error> {
        let b = &self.reader.budget;
        let pos = location(b, file)?;
        for (i, name) in b.visits(order.names.iter()).enumerate() {
            let entry = order::lookup(b, names, name?)?.and_then(|i| pages.get_mut(i));
            if let Some(entry) = entry {
                if entry.rank.is_some() {
                    self.scan.issue(b, Reason::Duplicate, &pos, true)?;
                } else {
                    entry.rank = Some(i);
                    entry.page.listed = true;
                }
            } else {
                self.scan.issue(b, Reason::Reference, &pos, true)?;
            }
        }
        let mut opening = None;
        let fallback = order.landing.is_none() && order.active.is_none();
        for (name, preferred) in [
            (order.landing.as_ref(), true),
            (order.active.as_ref(), order.landing.is_none()),
        ] {
            if let Some(name) = name {
                if order::lookup(b, names, name)?.is_some() {
                    if preferred {
                        opening = Some(name.clone());
                    }
                } else {
                    self.scan.issue(b, Reason::Reference, &pos, true)?;
                }
            }
        }
        Ok(OpeningPage {
            name: opening,
            fallback,
        })
    }

    fn bookmarks(&mut self, dir: &str) -> Result<List<Bookmark>, Error> {
        let names = self.reader.names(dir, DirectoryParts::Bookmarks)?;
        let mut out = List::default();
        for (name, ()) in names.iter() {
            self.reader.budget.step(1)?;
            if name.as_str() == "bookmarks.json" {
                continue;
            }
            let path = self.reader.child(dir, name)?;
            if !name.ends_with(".bookmark.json") {
                self.other_part(&path, name)?;
                continue;
            }
            let mut bookmark = Bookmark {
                status: pending(&self.reader.budget, &path)?,
                name: None,
                display_name: None,
                page: None,
                state_version: None,
                sections: List::default(),
                options: BookmarkOptions::default(),
            };
            match self.reader.read_pinned(path.clone(), BOOKMARK, None) {
                Ok(document) => {
                    bookmark.status = self
                        .scan(&document, |d, node| {
                            report_json::bookmark(d, node, &mut bookmark)
                        })?
                        .1;
                }
                Err(e) => bookmark.status = self.scan.unopened(&self.reader, &path, e)?,
            }
            self.reader.budget.list_push(&mut out, bookmark)?;
        }
        Ok(out)
    }

    fn bookmark_references(
        &mut self,
        pages: &List<PageEntry>,
        names: &Names,
        bookmarks: &mut List<Bookmark>,
    ) -> Result<(), Error> {
        let b = &self.reader.budget;
        for bookmark in b.visits(bookmarks.iter_mut()) {
            let bookmark = bookmark?;
            if let Some(name) = &bookmark.page {
                if let Some(page) = order::lookup(b, names, name)?.and_then(|i| pages.get(i)) {
                    for target in b.visits(bookmark.options.targets.iter()) {
                        if order::lookup(b, &page.visuals, target?)?.is_none() {
                            self.scan
                                .reject(b, &mut bookmark.status, Reason::Reference)?;
                        }
                    }
                } else {
                    self.scan
                        .reject(b, &mut bookmark.status, Reason::Reference)?;
                }
            }
            for name in b.visits(bookmark.sections.iter()) {
                if order::lookup(b, names, name?)?.is_none() {
                    self.scan
                        .reject(b, &mut bookmark.status, Reason::Reference)?;
                }
            }
        }
        Ok(())
    }

    fn sort_bookmarks(
        &mut self,
        list: &mut List<Bookmark>,
        order: &List<BookmarkOrder>,
        names: &Names,
        file: &str,
    ) -> Result<(), Error> {
        let b = &self.reader.budget;
        let pos = location(b, file)?;
        let mut rank = Index::default();
        let mut next = 0_usize;
        let mut add = |name: &Text| -> Result<(), Error> {
            if order::lookup(b, names, name)?.is_none() {
                self.scan.issue(b, Reason::Reference, &pos, true)?;
            } else if rank.get(b, name)?.is_some() {
                self.scan.issue(b, Reason::Duplicate, &pos, true)?;
            } else {
                rank.insert(b, name.clone(), next)?;
                next += 1;
            }
            Ok(())
        };
        for entry in b.visits(order.iter()) {
            let entry = entry?;
            if entry.display_name.is_some() {
                for child in b.visits(entry.children.iter()) {
                    add(&child?.name)?;
                }
            } else {
                add(&entry.name)?;
            }
        }
        let mut ranked = List::default();
        for item in b.visits(std::mem::take(list)) {
            let item = item?;
            let r = match item.name.as_ref() {
                Some(name) => rank.get(b, name)?.copied(),
                None => None,
            };
            b.list_push(&mut ranked, (r.unwrap_or(usize::MAX), item))?;
        }
        b.sort(
            &mut ranked,
            |(_, bm)| order::width(bm.name.as_ref()) + order::document_name(&bm.status).len(),
            |(ar, a), (br, b)| {
                (ar, &a.name, order::document_name(&a.status)).cmp(&(
                    br,
                    &b.name,
                    order::document_name(&b.status),
                ))
            },
        )?;
        for item in b.visits(ranked) {
            b.list_push(list, item?.1)?;
        }
        Ok(())
    }

    fn action_references(
        &mut self,
        pages: &mut List<PageEntry>,
        page_names: &Names,
        bookmark_names: &Names,
    ) -> Result<(), Error> {
        let b = &self.reader.budget;
        let mut kinds = List::default();
        for page in b.visits(pages.iter()) {
            b.list_push(&mut kinds, page?.page.kind.clone())?;
        }
        for page in b.visits(pages.iter_mut()) {
            for v in b.visits(page?.page.visuals.iter_mut()) {
                let v = v?;
                let Some(action) = &v.action else {
                    continue;
                };
                let Some(target) = &action.target else {
                    continue;
                };
                let valid = match action.kind {
                    ActionKind::Page => order::lookup(b, page_names, target)?.is_some(),
                    ActionKind::Bookmark => order::lookup(b, bookmark_names, target)?.is_some(),
                    ActionKind::Tooltip | ActionKind::Drillthrough => {
                        let want = if action.kind == ActionKind::Tooltip {
                            "Tooltip"
                        } else {
                            "Drillthrough"
                        };
                        order::lookup(b, page_names, target)?
                            .and_then(|i| kinds.get(i))
                            .and_then(Option::as_ref)
                            .is_some_and(|kind| kind.as_str() == want)
                    }
                    _ => true,
                };
                if !valid {
                    self.scan.reject(b, &mut v.status, Reason::Reference)?;
                }
            }
        }
        Ok(())
    }

    fn assets(
        &mut self,
        report: &str,
        data: &mut Report,
        pages: &mut List<PageEntry>,
    ) -> Result<(), Error> {
        let dir = self.reader.child(report, "StaticResources")?;
        let mut registered: Index<Option<usize>> = Index::default();
        let mut used = Index::default();
        for idx in self.reader.budget.visits(0..data.resources.len()) {
            let idx = idx?;
            let item = &data.resources[idx];
            let Some(name) = &item.name else {
                continue;
            };
            let key = resource_key(&self.reader.budget, &item.package, name)?;
            if let Some(prior) = registered.get(&self.reader.budget, &key)?.copied() {
                for i in prior.into_iter().chain([idx]) {
                    if let Some(r) = data.resources.get_mut(i) {
                        self.scan.refuse_entry(
                            &self.reader.budget,
                            &mut r.status,
                            Reason::Duplicate,
                        )?;
                    }
                }
                registered.insert(&self.reader.budget, key, None)?;
            } else {
                registered.insert(&self.reader.budget, key, Some(idx))?;
            }
        }
        for entry in pages.iter_mut() {
            self.reader.budget.step(1)?;
            for item in entry.page.visuals.iter_mut() {
                self.reader.budget.step(1)?;
                let Some(Content::Image(asset)) = &item.content else {
                    continue;
                };
                let key = resource_key(&self.reader.budget, &asset.package, &asset.item)?;
                let resource = order::lookup(&self.reader.budget, &registered, &key)?
                    .and_then(|i| data.resources.get_mut(i))
                    .filter(|r| r.package_type.as_str() == "RegisteredResources");
                if let Some(r) = resource {
                    if r.status.read
                        && r.kind.as_deref() == Some("Image")
                        && r.disabled != Some(true)
                    {
                        if r.payload.is_some() {
                            continue;
                        }
                        if let Some(raster) = self.raster(&dir, r, &mut used)? {
                            r.payload = Some(raster);
                            continue;
                        }
                    }
                    if let Some(code) = r.status.refused_by.clone() {
                        self.scan.inherit_part_refusal(&mut item.status, code)?;
                        continue;
                    }
                }
                self.scan
                    .reject(&self.reader.budget, &mut item.status, Reason::Reference)?;
            }
        }
        for theme in data.themes.iter_mut() {
            self.reader.budget.step(1)?;
            if theme.kind.as_str() != "RegisteredResources" {
                continue;
            }
            let b = &self.reader.budget;
            let package = b.text("RegisteredResources")?;
            let key = resource_key(b, &package, &theme.name)?;
            let resource = order::lookup(b, &registered, &key)?
                .and_then(|i| data.resources.get_mut(i))
                .filter(|r| r.package_type.as_str() == "RegisteredResources");
            let Some(r) = resource else {
                self.scan
                    .refuse_entry(b, &mut theme.status, Reason::Reference)?;
                continue;
            };
            if let Some(code) = r.status.refused_by.clone() {
                theme.status.refuse(code);
                continue;
            }
            let is_theme = match r.kind.as_deref() {
                Some("BaseTheme" | "CustomTheme") => true,
                // The pinned ripbi sample registers referenced JSON themes as Image.
                Some("Image") => r
                    .path
                    .as_deref()
                    .and_then(|p| p.as_bytes().last_chunk::<5>())
                    .is_some_and(|suffix| suffix.eq_ignore_ascii_case(b".json")),
                _ => false,
            };
            if r.disabled == Some(true) || !is_theme {
                self.scan
                    .refuse_entry(b, &mut theme.status, Reason::Reference)?;
                continue;
            }
            let path = match self.resource_path(&dir, r)? {
                Ok(path) => path,
                Err(code) => {
                    theme.status.refuse(code);
                    continue;
                }
            };
            let b = &self.reader.budget;
            if used.get(b, &path)?.is_some() {
                self.scan
                    .refuse_entry(b, &mut theme.status, Reason::Duplicate)?;
                continue;
            }
            used.insert(b, path.clone(), ())?;
            let part = match self.reader.read_theme(path.clone()) {
                Ok(doc) => {
                    let (palette, part) = self.scan(&doc, report_json::palette)?;
                    if let Some((display_name, colors)) = palette {
                        theme.display_name = Some(display_name);
                        theme.palette = colors;
                    }
                    part
                }
                Err(e) => self.scan.unopened(&self.reader, &path, e)?,
            };
            if let Some(code) = part.refused_by.clone() {
                r.status.refuse(code.clone());
                theme.status.refuse(code);
            }
            self.remember_refusal(part)?;
        }
        self.unused_assets(dir, &used)
    }

    fn resource_path(
        &mut self,
        dir: &str,
        resource: &mut Resource,
    ) -> Result<Result<Text, DiagnosticCode>, Error> {
        let b = &self.reader.budget;
        let resolve = || -> Result<Text, Error> {
            let path = resource.path.as_deref().ok_or(Reason::UnsafePath)?;
            b.work(resource.package.len().saturating_add(path.len()))?;
            if resource.package.contains('/') || path.split('/').any(|p| matches!(p, "." | "..")) {
                return Err(Reason::UnsafePath.into());
            }
            let base = self.reader.child(dir, &resource.package)?;
            self.reader.child(&base, path)
        };
        match resolve() {
            Ok(path) => Ok(Ok(path)),
            Err(error) if error.reason() == Reason::UnsafePath || path_bound(error.reason()) => {
                let reason = error.reason();
                self.scan.refuse_entry(b, &mut resource.status, reason)?;
                Ok(Err(reason.code()))
            }
            Err(error) => Err(error),
        }
    }

    fn raster(
        &mut self,
        dir: &str,
        resource: &mut Resource,
        used: &mut Index<()>,
    ) -> Result<Option<Raster>, Error> {
        let Ok(path) = self.resource_path(dir, resource)? else {
            return Ok(None);
        };
        if used.get(&self.reader.budget, &path)?.is_some() {
            self.scan
                .refuse_entry(&self.reader.budget, &mut resource.status, Reason::Duplicate)?;
            return Ok(None);
        }
        used.insert(&self.reader.budget, path.clone(), ())?;
        let result = self.reader.read_bytes(&path).and_then(|bytes| {
            let media_type = if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
                RasterMediaType::Png
            } else if bytes.starts_with(b"\xff\xd8\xff") {
                RasterMediaType::Jpeg
            } else {
                return Err(self
                    .reader
                    .part_error(&path, Reason::Unsupported, At::START, ""));
            };
            Ok(Raster {
                sha256: self.reader.record(&path, &bytes)?,
                bytes: bytes.len() as u64,
                media_type,
            })
        });
        match result {
            Ok(raster) => {
                self.scan.part(Use::Read);
                Ok(Some(raster))
            }
            Err(e) => {
                let part = self.scan.unopened(&self.reader, &path, e)?;
                resource.status.read = false;
                resource.status.refused_by = part.refused_by.clone();
                self.remember_refusal(part)?;
                Ok(None)
            }
        }
    }

    fn unused_assets(&mut self, dir: Text, used: &Index<()>) -> Result<(), Error> {
        let mut pending = List::default();
        self.reader.budget.list_push(&mut pending, dir)?;
        while let Some(dir) = pending.pop() {
            self.reader.budget.step(1)?;
            let entries = self.reader.names(&dir, DirectoryParts::FixedNames)?;
            for (name, ()) in entries.iter() {
                self.reader.budget.step(1)?;
                let path = match self.reader.child(&dir, name) {
                    Ok(path) => path,
                    Err(error) if path_bound(error.reason()) => {
                        let part = self.scan.unopened(&self.reader, &dir, error)?;
                        self.remember_refusal(part)?;
                        continue;
                    }
                    Err(error) => return Err(error),
                };
                if used.get(&self.reader.budget, &path)?.is_some() {
                    continue;
                }
                match self.reader.meta(&path) {
                    Ok(Some(meta)) if meta.is_dir() && name.as_str() != "CustomVisuals" => {
                        self.reader.budget.list_push(&mut pending, path)?;
                    }
                    Ok(_) => self.scan.exclude(
                        &self.reader.budget,
                        &path,
                        Some(Ignore::UnusedPayload),
                        None,
                    )?,
                    Err(e) => {
                        let part = self.scan.unopened(&self.reader, &path, e)?;
                        self.remember_refusal(part)?;
                    }
                }
            }
        }
        Ok(())
    }
}

pub(crate) fn path_bound(reason: Reason) -> bool {
    matches!(
        reason,
        Reason::Limit(Limit {
            bound: Bound::PathBytes | Bound::PathDepth,
            ..
        })
    )
}

fn count_refused_filters(
    b: &Budget,
    filters: &List<Filter>,
    counts: &mut InventoryCounts,
) -> Result<(), Error> {
    for filter in b.visits(filters.iter()) {
        counts.not_read += u64::from(filter?.refused_by.is_some());
    }
    Ok(())
}

struct OpeningPage {
    name: Option<Text>,
    fallback: bool,
}

fn resource_key(b: &Budget, package: &str, item: &str) -> Result<Text, Error> {
    let id = b
        .node(NodeKind::new("pbi-resource"), &[package, item])?
        .ok_or(Reason::Invalid)?;
    Ok(b.text(id.as_str())?)
}

fn pending(b: &Budget, path: &str) -> Result<Disposition, Error> {
    Ok(Disposition {
        read: false,
        refused_by: None,
        position: location(b, path)?,
    })
}

fn empty_page(b: &Budget, path: &str) -> Result<Page, Error> {
    Ok(Page {
        status: pending(b, path)?,
        id: None,
        name: None,
        display_name: None,
        width: None,
        height: None,
        display_option: None,
        visibility: None,
        kind: None,
        listed: false,
        filters: List::default(),
        filter_blocker: None,
        binding: None,
        interactions: List::default(),
        formatting: List::default(),
        visuals: List::default(),
    })
}

fn empty_visual(b: &Budget, path: &str) -> Result<Visual, Error> {
    Ok(Visual {
        status: pending(b, path)?,
        id: None,
        name: None,
        parent: None,
        rectangle: None,
        hidden: None,
        is_group: false,
        facts: crate::facts::VisualFacts::default(),
        group_label: None,
        group_mode: None,
        visual_type: None,
        query: None,
        filters: List::default(),
        filter_blocker: None,
        selection: None,
        slicer_objects_read: false,
        advanced_slicer: None,
        content: None,
        sync: None,
        action: None,
        drill_filter_other_visuals: None,
        formatting: List::default(),
    })
}
