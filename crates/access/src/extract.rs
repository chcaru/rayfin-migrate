use std::collections::btree_map::Entry;
use std::io::{Read, Seek};
use std::path::Path;

use rfm_bounded::archive::Archive;
use rfm_ir::{DiagnosticCode, NodeId, NodeKind, Severity};
use roxmltree::Node;

use crate::coverage::{InventoryCoverage, TextScan, TextUse, XmlScan};
use crate::diagnose::{Position, Reports, report, root_id, try_report_individually};
use crate::inventory::{
    DataMacro, ExternalSource, HeldAs, Inventory, InventoryEntry, InventoryKind, InventoryRead,
    LinkedTable, Macro, Module, NamedObject, NotRead, Report, UnknownObjectType,
};
use crate::objects::{Metadata, ObjectParts};
use crate::part::NAVIGATION_PANE_PATH;
use crate::values::Values;
use crate::working::{BTreeMap, String, Vec};
use crate::{
    Error, Limits, Part, PartKind, codes, design, kind, names, objects, open_archive, open_source,
    resources, tables, text, vba, xml,
};
use rfm_bounded::archive::EntryError as PartError;
use rfm_bounded::budget::{Budget, Kept, KeptList, Spent};
use rfm_bounded::xml::XmlRefusal as Refusal;

const UNREAD_VBA_MODULE: &str =
    "The VBA module's function names were not read; calls to its functions may be admitted.";
const UNKNOWN_PANE_MODULE: &str = "The tool could not tell whether this row names a VBA module; if it does, \
     the module's function names were not read and calls to its functions may be admitted.";
const UNREAD_PANE_MODULES: &str =
    "Modules without a part could not be found; calls to their functions may be admitted.";
// These are the other navigation-pane tables Access writes under dataroot.
const NAVIGATION_PANE_SIBLINGS: [&str; 2] =
    ["MSysNavPaneGroupCategories", "MSysNavPaneGroupToObjects"];

/// Opens a template package and reads its inventory with default [`Limits`].
///
/// # Errors
///
/// As for [`crate::open`], or [`Error::TotalContentLimit`] if the total uncompressed byte budget
/// is exceeded. [`Error::Budget`] refuses the whole package when its retention or work budget
/// is spent. A part that cannot be read is otherwise reported in the inventory diagnostics.
pub fn open_inventory(path: impl AsRef<Path>) -> Result<InventoryRead, Error> {
    open_inventory_with(path, &Limits::default())
}

/// Opens a template package and reads its inventory with the given limits.
///
/// # Errors
///
/// As for [`open_inventory`].
pub fn open_inventory_with(
    path: impl AsRef<Path>,
    limits: &Limits,
) -> Result<InventoryRead, Error> {
    let (reader, file_name) = open_source(path.as_ref())?;
    read_inventory(reader, &file_name, limits)
}

/// Reads the inventory of a template package from a seekable source.
///
/// # Errors
///
/// As for [`open_inventory`].
pub fn read_inventory<R: Read + Seek>(
    reader: R,
    file_name: &str,
    limits: &Limits,
) -> Result<InventoryRead, Error> {
    let budget = limits.budget();
    let (archive, package, indices) = open_archive(reader, file_name, limits, &budget)?;
    let mut scan = Scan {
        archive,
        parts: &package.parts,
        indices: &indices,
        limits: *limits,
        budget: &budget,
        objects: ObjectParts::default(),
        known: BTreeMap::new(),
        next_positions: [0; InventoryKind::COUNT],
        current_object: None,
        rows_owners: BTreeMap::new(),
        macro_owners: BTreeMap::new(),
        template_format: None,
        inventory: Inventory::default(),
        xml_coverage: XmlScan::default(),
        text_coverage: TextScan::default(),
        diagnostics: Reports::new(&budget),
    };
    // Read names and companions before objects, and objects before their rows and references.
    let mut order = Vec::new();
    let mut has_navigation_pane = false;
    for (part, index) in package.parts.iter().zip(indices.iter().copied()) {
        has_navigation_pane |= part.kind == PartKind::NavigationPane;
        budget.step(1)?;
        budget.work(part.name.as_str().len())?;
        budget.record::<(u8, &Part, usize)>()?;
        order.push((read_order(part), part, index));
    }
    if !has_navigation_pane && let Some(part) = crate::document_path(&budget, NAVIGATION_PANE_PATH)?
    {
        report(
            &mut scan.diagnostics,
            &part,
            codes::NAVIGATION_PANE_MISSING,
            Severity::Warning,
            || {
                (
                    None,
                    None,
                    "The package has no navigation pane part. The tool could not look for modules \
                 without a part; calls to their functions may be admitted.",
                )
            },
        )?;
        scan.diagnostics.finish_part(&part)?;
    }
    budget.sorting(order.iter().map(|_| 0))?;
    order.sort_by_key(|&(priority, _, _)| priority);
    for (_, part, index) in order {
        budget.step(1)?;
        scan.part(part, index)?;
        scan.diagnostics.finish_part(&part.name)?;
    }
    scan.inventory.finish(&budget)?;
    let diagnostics = scan.diagnostics.finish()?;
    let coverage = InventoryCoverage {
        xml: scan.xml_coverage.finish(&budget)?,
        text: scan.text_coverage.finish(&budget)?,
    };
    scan.inventory.budget_used = budget.used();
    let Scan {
        template_format,
        inventory,
        ..
    } = scan;
    Ok(InventoryRead {
        package,
        template_format,
        inventory,
        coverage,
        diagnostics: diagnostics.listed,
        diagnostic_counts_by_code: diagnostics.by_code,
        diagnostic_counts_by_severity: diagnostics.by_severity,
    })
}

fn read_order(part: &Part) -> u8 {
    if objects::is_metadata(part)
        || objects::relationship_owner(part.name.as_str()).is_some()
        || resources::is_relationship_part(part)
    {
        return 0;
    }
    match part.kind {
        PartKind::TableRows | PartKind::DataMacro => 2,
        PartKind::NavigationPane | PartKind::Relationships => 3,
        _ => 1,
    }
}

fn navigation_rows<'b, 'a, 'input>(
    budget: &'b Budget,
    root: Node<'a, 'input>,
) -> Result<impl Iterator<Item = Result<Node<'a, 'input>, Spent>> + use<'b, 'a, 'input>, Spent> {
    let data = if xml::is(root, None, "root") {
        xml::child(budget, root, "dataroot")?
    } else {
        None
    };
    Ok(xml::named_children(
        budget,
        data,
        None,
        "MSysNavPaneObjectIDs",
    ))
}

fn data_macros<'b, 'a, 'input>(
    budget: &'b Budget,
    root: Node<'a, 'input>,
) -> impl Iterator<Item = Result<Node<'a, 'input>, Spent>> + use<'b, 'a, 'input> {
    xml::named_children(
        budget,
        xml::is(root, Some(xml::DATA_MACROS), "DataMacros").then_some(root),
        Some(xml::DATA_MACROS),
        "DataMacro",
    )
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum ObjectBody {
    PaneOnly,
    Refused,
    Read,
}

type KnownObjects = BTreeMap<PartKind, BTreeMap<Kept, ObjectBody>>;

enum NavigationEntry {
    Missing(PartKind, NodeKind, InventoryKind),
    Unknown {
        type_code: Option<i64>,
        has_matching_part: bool,
    },
}

fn navigation_entry(
    budget: &Budget,
    row: Node<'_, '_>,
    known: &KnownObjects,
) -> Result<(String, bool, Option<NavigationEntry>), Spent> {
    let name = xml::child_text(budget, row, "Name")?.unwrap_or_default();
    let system = objects::is_system_object(&name);
    let type_code = xml::number_in_child(budget, row, "Type")?;
    let entry = match type_code.and_then(objects::navigation_kind) {
        Some(kind) if !system || kind == PartKind::Module => {
            let listed = if let Some(names) = known.get(&kind) {
                budget.ordered_probe(names.len(), name.len())?;
                names.contains_key(name.as_str())
            } else {
                false
            };
            if listed {
                None
            } else {
                objects::node_kind(kind)
                    .zip(InventoryKind::for_part(kind))
                    .map(|(node, list)| NavigationEntry::Missing(kind, node, list))
            }
        }
        Some(_) => None,
        None => {
            let has_matching_part = if let Some(names) = known.get(&PartKind::Module) {
                budget.ordered_probe(names.len(), name.len())?;
                names
                    .get(name.as_str())
                    .is_some_and(|body| *body != ObjectBody::PaneOnly)
            } else {
                false
            };
            Some(NavigationEntry::Unknown {
                type_code,
                has_matching_part,
            })
        }
    };
    Ok((name, system, entry))
}

fn xml_has_overlong_name(budget: &Budget, part: &Part, root: Node<'_, '_>) -> Result<bool, Spent> {
    match part.kind {
        PartKind::Table => tables::has_overlong_name(budget, root),
        PartKind::ObjectProperties if objects::is_metadata(part) => {
            Ok(xml::is(root, Some(objects::METADATA), "AccessObject")
                && xml::long_name_in_child(budget, root, "Name")?)
        }
        PartKind::LinkedTable => Ok(xml::is(root, Some(xml::APPLICATION), "LinkedTable")
            && xml::long_name_in_child(budget, root, "ForeignName")?),
        PartKind::DataMacro => {
            for node in data_macros(budget, root) {
                if let Some(event) = xml::attr(budget, node?, "Event")?
                    && names::too_long(budget, event)?
                {
                    return Ok(true);
                }
            }
            Ok(false)
        }
        PartKind::Relationships => tables::has_overlong_relationship_name(budget, root),
        PartKind::NavigationPane => {
            for row in navigation_rows(budget, root)? {
                if xml::long_name_in_child(budget, row?, "Name")? {
                    return Ok(true);
                }
            }
            Ok(false)
        }
        _ => Ok(false),
    }
}

fn xml_limit_message(refusal: Refusal) -> &'static str {
    match refusal {
        Refusal::StartMarkers => "The part exceeds the XML markup marker limit and was not read.",
        Refusal::EqualsSigns => "The part exceeds the XML equals sign limit and was not read.",
        Refusal::TagAttributes => {
            "A tag exceeds the XML attribute limit and the part was not read."
        }
        Refusal::XmlnsOccurrences => {
            "The part exceeds the raw XML namespace marker limit and was not read."
        }
        Refusal::NamespaceUriLength => {
            "The part exceeds the XML namespace URI length limit and was not read."
        }
        Refusal::LineFeeds => "The part exceeds the XML line feed limit and was not read.",
        Refusal::NameLength => "A name exceeds the length limit; the object was not read.",
    }
}

struct Scan<'a, R> {
    archive: Archive<R>,
    parts: &'a [Part],
    indices: &'a [usize],
    limits: Limits,
    budget: &'a Budget,
    objects: ObjectParts,
    known: KnownObjects,
    next_positions: [usize; InventoryKind::COUNT],
    current_object: Option<(InventoryKind, usize)>,
    rows_owners: BTreeMap<Kept, usize>,
    macro_owners: BTreeMap<Kept, usize>,
    template_format: Option<u8>,
    inventory: Inventory,
    xml_coverage: XmlScan,
    text_coverage: TextScan,
    diagnostics: Reports<'a>,
}

impl<R: Read + Seek> Scan<'_, R> {
    fn next_position(&mut self, kind: InventoryKind) -> usize {
        let next = &mut self.next_positions[kind as usize];
        let position = *next;
        *next += 1;
        position
    }

    fn remember_body(
        &mut self,
        kind: PartKind,
        name: &Kept,
        body: ObjectBody,
    ) -> Result<(), Spent> {
        let names = self.budget.entry(&mut self.known, kind)?;
        self.budget.ordered_probe(names.len(), name.len())?;
        if let Some(recorded) = names.get_mut(name) {
            *recorded = (*recorded).max(body);
        } else {
            self.budget.ordered_probe(names.len(), name.len())?;
            self.budget.record::<(Kept, ObjectBody)>()?;
            names.insert(name.clone(), body);
        }
        Ok(())
    }

    fn keep_refusal(&mut self, kind: InventoryKind, object: NotRead) -> Result<(), Spent> {
        let budget = self.budget;
        let inventory = &mut self.inventory;
        use InventoryKind::*;
        match kind {
            Tables => budget.push(&mut inventory.tables, InventoryEntry::NotRead(object)),
            LinkedTables => budget.push(
                &mut inventory.linked_tables,
                InventoryEntry::NotRead(object),
            ),
            DataMacros => budget.push(&mut inventory.data_macros, InventoryEntry::NotRead(object)),
            Queries => budget.push(&mut inventory.queries, InventoryEntry::NotRead(object)),
            Forms => budget.push(&mut inventory.forms, InventoryEntry::NotRead(object)),
            Reports => budget.push(&mut inventory.reports, InventoryEntry::NotRead(object)),
            Macros => budget.push(&mut inventory.macros, InventoryEntry::NotRead(object)),
            Modules => budget.push(&mut inventory.modules, InventoryEntry::NotRead(object)),
        }
    }

    fn mark_refused(&mut self, part: &Part, code: DiagnosticCode) -> Result<(), Spent> {
        if let Some((kind, position)) = self.current_object {
            let name = if kind == InventoryKind::DataMacros {
                self.budget
                    .ordered_probe(self.macro_owners.len(), part.name.as_str().len())?;
                self.macro_owners
                    .get(part.name.as_str())
                    .and_then(|&owner| self.inventory.tables[owner].as_read())
                    .map(|table| table.name.clone())
            } else if let Some(Metadata::Read { name, .. }) =
                self.objects.metadata(self.budget, part)?
            {
                let name = name.clone();
                self.remember_body(part.kind, &name, ObjectBody::Refused)?;
                Some(name)
            } else {
                None
            };
            self.keep_refusal(kind, NotRead::new(code, name, position))?;
        } else if objects::is_metadata(part) {
            self.objects
                .refuse_metadata(self.budget, part.name.as_str(), code)?;
        }
        Ok(())
    }

    fn refuse<M: AsRef<str>>(
        &mut self,
        part: &Part,
        code: DiagnosticCode,
        severity: Severity,
        details: impl FnOnce() -> (Option<Position>, Option<NodeId>, M),
    ) -> Result<(), Spent> {
        if part.kind == PartKind::NavigationPane
            && [
                codes::UNREADABLE_PART,
                codes::PART_TOO_LARGE,
                codes::NAME_TOO_LONG,
            ]
            .contains(&code)
        {
            report(
                &mut self.diagnostics,
                &part.name,
                code.clone(),
                severity,
                || {
                    let (position, node, message) = details();
                    let message = format!("{} {UNREAD_PANE_MODULES}", message.as_ref());
                    (position, node, message)
                },
            )?;
        } else {
            report(
                &mut self.diagnostics,
                &part.name,
                code.clone(),
                severity,
                details,
            )?;
        }
        self.mark_refused(part, code)
    }

    fn refuse_name(&mut self, part: &Part) -> Result<(), Spent> {
        self.refuse(part, codes::NAME_TOO_LONG, Severity::Warning, || {
            (
                None,
                None,
                "A name exceeds the length limit; the object was not read.",
            )
        })
    }

    fn part(&mut self, part: &Part, index: usize) -> Result<(), Error> {
        // Each kind's body parts share a read priority, preserving their package order.
        self.current_object =
            InventoryKind::for_part(part.kind).map(|kind| (kind, self.next_position(kind)));
        match part.kind {
            PartKind::Resource => return Ok(()),
            PartKind::Unrecognised => {
                report(
                    &mut self.diagnostics,
                    &part.name,
                    codes::UNKNOWN_PART,
                    Severity::Warning,
                    || (None, None, "The part is of no known kind and was not read."),
                )?;
                return Ok(());
            }
            _ => {}
        }
        let text = match self
            .archive
            .read_text(index, self.limits.part_bytes(part.kind))
        {
            Ok(text) => text,
            Err(PartError::TotalLimit) => return Err(Error::TotalContentLimit),
            Err(error) => {
                let (code, severity) = if error == PartError::TooLarge {
                    (codes::PART_TOO_LARGE, Severity::Warning)
                } else {
                    (codes::UNREADABLE_PART, Severity::Error)
                };
                self.refuse(part, code, severity, || {
                    let message = if part.kind == PartKind::Module {
                        format!("{error} {UNREAD_VBA_MODULE}")
                    } else {
                        error.to_string()
                    };
                    (None, None, message)
                })?;
                return Ok(());
            }
        };
        let text = text.as_str();
        if part.kind == PartKind::Module {
            if let Some((name, _)) = self.identify(part)? {
                let functions = &mut self.inventory.vba_functions;
                vba::functions(self.budget, text, |name| {
                    let name = self
                        .budget
                        .keep_with(name.len(), || resources::case_key(name).into())?;
                    self.budget
                        .ordered_probe(functions.len(), name.as_str().len())?;
                    if !functions.contains_key(name.as_str()) {
                        self.budget.insert(functions, name, true)?;
                    }
                    Ok(())
                })?;
                self.budget.work(text.len())?;
                let lines = self
                    .budget
                    .visits(text.trim_end_matches(['\r', '\n']).split_terminator('\n'))
                    .try_fold(0, |count, line| line.map(|_| count + 1))?;
                self.budget.push(
                    &mut self.inventory.modules,
                    InventoryEntry::Read(Module { name, lines }),
                )?;
            }
            return Ok(());
        }
        if part.kind.is_block_text() {
            self.block_text(part, text)?;
            return Ok(());
        }
        match xml::parse(text, self.budget) {
            Ok(doc) => return self.xml(part, doc.root_element()),
            Err(xml::ParseError::Budget(spent)) => return Err(spent.into()),
            Err(xml::ParseError::Preflight(Refusal::NameLength)) => self.refuse_name(part),
            Err(xml::ParseError::Preflight(refusal)) => {
                self.refuse(part, codes::PART_TOO_LARGE, Severity::Warning, || {
                    (None, None, xml_limit_message(refusal))
                })
            }
            Err(xml::ParseError::NodeLimit) => {
                self.refuse(part, codes::PART_TOO_LARGE, Severity::Warning, || {
                    (
                        None,
                        None,
                        "The part exceeds the XML node limit and was not read.",
                    )
                })
            }
            Err(xml::ParseError::Malformed(position)) => {
                self.refuse(part, codes::UNREADABLE_PART, Severity::Error, || {
                    (
                        Some(position),
                        None,
                        "The part is not well-formed XML and was not read.",
                    )
                })
            }
        }?;
        Ok(())
    }

    fn refuse_text(&mut self, part: &Part, error: text::TextError) -> Result<(), Spent> {
        let (code, severity) = if matches!(error, text::TextError::Syntax { .. }) {
            (codes::UNREADABLE_PART, Severity::Error)
        } else {
            (codes::PART_TOO_LARGE, Severity::Warning)
        };
        self.refuse(part, code, severity, || {
            let message = error.to_string();
            let position = match error {
                text::TextError::Syntax { position, .. } => Some(position),
                _ => None,
            };
            (position, None, message)
        })
    }

    fn block_text(&mut self, part: &Part, text: &str) -> Result<(), Spent> {
        let tree = match text::parse(
            text,
            part.kind == PartKind::Query,
            matches!(part.kind, PartKind::Form | PartKind::Report),
            self.budget,
        ) {
            Ok(tree) => tree,
            Err(text::TextError::Budget(spent)) => return Err(spent),
            Err(error) => return self.refuse_text(part, error),
        };
        if tree.has_overlong_property_name(self.budget)?
            || (matches!(part.kind, PartKind::Form | PartKind::Report)
                && design::has_overlong_name(self.budget, &tree, part.kind == PartKind::Report)?)
        {
            return self.refuse_name(part);
        }
        let mut use_ = TextUse::Omitted;
        if let Some((name, id)) = self.identify(part)? {
            use_ = TextUse::Inventory;
            match part.kind {
                PartKind::Query => {
                    // EngineSql is reported separately; this count includes even unlisted warnings.
                    let code = codes::EXTERNAL_SOURCE_UNDECIDED;
                    let before = self.diagnostics.count_code(&code)?;
                    let query =
                        design::read_query(&tree, name, &id, &part.name, &mut self.diagnostics)?;
                    let other_undecided = self.diagnostics.count_code(&code)? != before;
                    let evidence = crate::query_design::form_evidence(
                        self.budget,
                        &tree,
                        &query,
                        other_undecided,
                    )?;
                    if evidence.blockers != 0 || !evidence.other_expressions.is_empty() {
                        let evidence_by_query = &mut self.inventory.form_query_evidence;
                        self.budget
                            .ordered_probe(evidence_by_query.len(), query.name.as_str().len())?;
                        if let Some(previous) = evidence_by_query.get_mut(query.name.as_str()) {
                            previous.blockers |= evidence.blockers;
                            for expression in self.budget.visits(&evidence.other_expressions) {
                                self.budget
                                    .push(&mut previous.other_expressions, expression?.clone())?;
                            }
                        } else {
                            self.budget
                                .insert(evidence_by_query, query.name.clone(), evidence)?;
                        }
                    }
                    if query.held_as == HeldAs::Other {
                        use_ = TextUse::QueryFromEngine;
                    }
                    self.budget
                        .push(&mut self.inventory.queries, InventoryEntry::Read(query))?;
                }
                PartKind::Form | PartKind::Report => {
                    let is_report = part.kind == PartKind::Report;
                    let (design, group_levels) = design::read_design(
                        &tree,
                        name,
                        is_report,
                        &mut Values::new(&part.name, &id, &mut self.diagnostics).with_text(text),
                    )?;
                    resources::check_design(
                        part,
                        &design,
                        &self.inventory.resources,
                        &mut self.diagnostics,
                    )?;
                    if is_report {
                        self.budget.push(
                            &mut self.inventory.reports,
                            InventoryEntry::Read(Report {
                                design,
                                group_levels,
                            }),
                        )?;
                    } else {
                        self.budget
                            .push(&mut self.inventory.forms, InventoryEntry::Read(design))?;
                    }
                }
                PartKind::Macro => self.budget.push(
                    &mut self.inventory.macros,
                    InventoryEntry::Read(Macro {
                        name,
                        actions: Values::new(&part.name, &id, &mut self.diagnostics)
                            .actions(&tree, text::ROOT)?,
                    }),
                )?,
                _ => {}
            }
        }

        self.text_coverage
            .read(part, &tree, use_, &mut self.diagnostics)
    }

    fn xml(&mut self, part: &Part, root: Node<'_, '_>) -> Result<(), Error> {
        let budget = self.budget;
        if xml_has_overlong_name(budget, part, root)? {
            return Ok(self.refuse_name(part)?);
        }
        let positions = xml::Positions::new(root.document(), part.kind == PartKind::TableRows);
        let (row_owner, macro_owner) = match part.kind {
            PartKind::TableRows => {
                budget.ordered_probe(self.rows_owners.len(), part.name.as_str().len())?;
                (self.rows_owners.get(part.name.as_str()).copied(), None)
            }
            PartKind::DataMacro => {
                budget.ordered_probe(self.macro_owners.len(), part.name.as_str().len())?;
                (None, self.macro_owners.get(part.name.as_str()).copied())
            }
            _ => (None, None),
        };
        let unowned_macro = part.kind == PartKind::DataMacro && macro_owner.is_none();
        let missing_metadata = matches!(part.kind, PartKind::Table | PartKind::LinkedTable)
            && !matches!(
                self.objects.metadata(budget, part)?,
                Some(Metadata::Read { .. })
            );
        let row_name = row_owner
            .and_then(|owner| self.inventory.tables[owner].as_read())
            .map(|table| table.name.as_str());
        self.xml_coverage.read(
            part,
            root,
            row_name,
            unowned_macro || missing_metadata,
            &positions,
            &mut self.diagnostics,
        )?;
        match part.kind {
            PartKind::Template if xml::is(root, Some(xml::TEMPLATE), "Template") => {
                if let Some(format) = xml::child(budget, root, "TemplateFormat")? {
                    let value = xml::text(budget, format)?;
                    budget.work(value.len())?;
                    let value = value.trim();
                    self.template_format = value
                        .bytes()
                        .all(|byte| byte.is_ascii_digit())
                        .then(|| crate::number::parse_integer(value))
                        .flatten();
                    if self.template_format != Some(2) {
                        report(
                            &mut self.diagnostics,
                            &part.name,
                            codes::UNKNOWN_FORMAT,
                            Severity::Warning,
                            || {
                                (
                                    None,
                                    None,
                                    "The template did not state format 2. Reading will continue.",
                                )
                            },
                        )?;
                    }
                }
            }
            PartKind::ObjectProperties if objects::is_metadata(part) => {
                self.objects
                    .read_metadata(self.budget, part.name.as_str(), root)?;
            }
            PartKind::Packaging => {
                self.objects
                    .read_targets(self.budget, part.name.as_str(), root)?;
                if resources::is_relationship_part(part) {
                    resources::Reader {
                        archive: &mut self.archive,
                        parts: self.parts,
                        indices: self.indices,
                        limits: self.limits,
                        diagnostics: &mut self.diagnostics,
                    }
                    .read(
                        part,
                        root,
                        &positions,
                        &mut self.inventory.resources,
                    )?;
                }
            }
            PartKind::Table => self.table(part, root, &positions)?,
            PartKind::LinkedTable => self.linked_table(part, root)?,
            PartKind::TableRows if xml::is(root, None, "root") => {
                if let Some(table) =
                    row_owner.and_then(|owner| self.inventory.tables[owner].as_read_mut())
                {
                    table.rows = Some(tables::count_rows(budget, root, &table.name)?);
                }
            }
            PartKind::DataMacro if unowned_macro => {
                report(
                    &mut self.diagnostics,
                    &part.name,
                    codes::OBJECT_METADATA,
                    Severity::Warning,
                    || {
                        (
                            None,
                            None,
                            "The data macro has no inventoried table owner and was not read.",
                        )
                    },
                )?;
                if let Some((kind, position)) = self.current_object {
                    self.keep_refusal(kind, NotRead::new(codes::OBJECT_METADATA, None, position))?;
                }
            }
            PartKind::DataMacro if xml::is(root, Some(xml::DATA_MACROS), "DataMacros") => {
                if let Some(table) =
                    macro_owner.and_then(|owner| self.inventory.tables[owner].as_read())
                {
                    let mut events = KeptList::default();
                    for node in data_macros(budget, root) {
                        if let Some(event) = xml::attr(budget, node?, "Event")? {
                            budget.push(&mut events, budget.keep(event)?)?;
                        }
                    }
                    budget.push(
                        &mut self.inventory.data_macros,
                        InventoryEntry::Read(DataMacro {
                            table: table.name.clone(),
                            events,
                        }),
                    )?;
                }
            }
            PartKind::DataMacro => {
                report(
                    &mut self.diagnostics,
                    &part.name,
                    codes::OBJECT_METADATA,
                    Severity::Warning,
                    || {
                        (
                            None,
                            None,
                            "The data macro's root is not a data macro list, so it was not read.",
                        )
                    },
                )?;
                if let Some((kind, position)) = self.current_object {
                    let name = macro_owner
                        .and_then(|owner| self.inventory.tables[owner].as_read())
                        .map(|table| table.name.clone());
                    self.keep_refusal(kind, NotRead::new(codes::OBJECT_METADATA, name, position))?;
                }
            }
            PartKind::Relationships => {
                let links = self.known.get(&PartKind::LinkedTable);
                tables::read_relationships(
                    root,
                    &self.inventory.tables,
                    |name| {
                        if let Some(names) = links {
                            budget.ordered_probe(names.len(), name.len())?;
                            Ok(names.get(name) == Some(&ObjectBody::Read))
                        } else {
                            Ok(false)
                        }
                    },
                    &part.name,
                    &positions,
                    &mut self.diagnostics,
                    &mut self.inventory.relationships,
                )?;
            }
            PartKind::NavigationPane => self.navigation_pane(part, root, &positions)?,
            _ => {}
        }
        Ok(())
    }

    fn identify(&mut self, part: &Part) -> Result<Option<(Kept, NodeId)>, Spent> {
        let Some(kind) = objects::node_kind(part.kind) else {
            return Ok(None);
        };
        let name = match self.objects.metadata(self.budget, part)? {
            Some(Metadata::Read { name, .. }) => name.clone(),
            Some(Metadata::Refused(code)) => {
                if part.kind == PartKind::Module {
                    report(
                        &mut self.diagnostics,
                        &part.name,
                        codes::OBJECT_METADATA,
                        Severity::Warning,
                        || (None, None, UNREAD_VBA_MODULE),
                    )?;
                }
                if let Some((kind, position)) = self.current_object {
                    self.keep_refusal(kind, NotRead::new(code.clone(), None, position))?;
                }
                return Ok(None);
            }
            None => {
                report(
                    &mut self.diagnostics,
                    &part.name,
                    codes::OBJECT_METADATA,
                    Severity::Warning,
                    || {
                        let message = if part.kind == PartKind::Module {
                            "The VBA module lacks matching metadata and was not read; calls to its functions may be admitted."
                        } else {
                            "The object lacks matching metadata and was not read."
                        };
                        (None, None, message)
                    },
                )?;
                if let Some((kind, position)) = self.current_object {
                    self.keep_refusal(kind, NotRead::new(codes::OBJECT_METADATA, None, position))?;
                }
                return Ok(None);
            }
        };
        let id = self
            .objects
            .assign_id(kind, &name, &part.name, &mut self.diagnostics)?;
        self.remember_body(part.kind, &name, ObjectBody::Read)?;
        Ok(Some((name, id)))
    }

    fn table(
        &mut self,
        part: &Part,
        root: Node<'_, '_>,
        positions: &xml::Positions<'_, '_>,
    ) -> Result<(), Spent> {
        let Some((name, id)) = self.identify(part)? else {
            return Ok(());
        };
        let owner = self.inventory.tables.len();
        if let Some(targets) = self.objects.targets(self.budget, part)? {
            if let Some(rows) = &targets.rows {
                claim_companion(
                    &mut self.rows_owners,
                    rows,
                    owner,
                    part,
                    &id,
                    "This table names a rows part that already has an owner. No rows were kept for this table.",
                    &mut self.diagnostics,
                )?;
            }
            if let Some(data_macro) = &targets.data_macro {
                claim_companion(
                    &mut self.macro_owners,
                    data_macro,
                    owner,
                    part,
                    &id,
                    "This table names a data macro part that already has an owner. No data macro was kept for this table.",
                    &mut self.diagnostics,
                )?;
            }
        }
        let table = tables::read_table(
            root,
            name,
            &id,
            &part.name,
            positions,
            &mut self.diagnostics,
        )?;
        self.budget
            .push(&mut self.inventory.tables, InventoryEntry::Read(table))
    }

    fn linked_table(&mut self, part: &Part, root: Node<'_, '_>) -> Result<(), Spent> {
        let Some((name, id)) = self.identify(part)? else {
            return Ok(());
        };
        let linked = xml::is(root, Some(xml::APPLICATION), "LinkedTable").then_some(root);
        let budget = self.budget;
        let foreign_name = Values::new(&part.name, &id, &mut self.diagnostics).optional(
            linked
                .map(|root| xml::child_text(budget, root, "ForeignName"))
                .transpose()?
                .flatten(),
            "foreign name",
        )?;
        let has_data_source = if let Some(root) = linked
            && let Some(source) = xml::child(budget, root, "DataSourceName")?
        {
            xml::has_text(budget, source)?
        } else {
            false
        };
        self.budget.push(
            &mut self.inventory.linked_tables,
            InventoryEntry::Read(LinkedTable {
                name,
                foreign_name,
                has_data_source,
                external_source: ExternalSource::External,
            }),
        )?;
        report(
            &mut self.diagnostics,
            &part.name,
            codes::LINK_ONLY,
            Severity::Warning,
            || {
                (
                    None,
                    Some(id),
                    "The package holds the link only, without schema or rows.",
                )
            },
        )
    }

    fn navigation_pane(
        &mut self,
        part: &Part,
        root: Node<'_, '_>,
        positions: &xml::Positions<'_, '_>,
    ) -> Result<(), Spent> {
        let budget = self.budget;
        let mut dataroots = xml::named_children(
            budget,
            xml::is(root, None, "root").then_some(root),
            None,
            "dataroot",
        );
        let data = dataroots.next().transpose()?;
        let multiple = dataroots.next().transpose()?.is_some();
        let mut other_elements = false;
        let mut unlisted = 0;
        for row in xml::children(budget, data) {
            let row = row?;
            if !xml::is(row, None, "MSysNavPaneObjectIDs") {
                other_elements |= row.tag_name().namespace().is_some()
                    || !NAVIGATION_PANE_SIBLINGS.contains(&row.tag_name().name());
                continue;
            }
            let (name, system, entry) = navigation_entry(budget, row, &self.known)?;
            self.inventory.navigation_pane.objects_named += 1;
            self.inventory.navigation_pane.system_objects += usize::from(system);
            match entry {
                Some(NavigationEntry::Missing(kind, node_kind, list)) => {
                    let name = self.budget.keep(&name)?;
                    let listed = try_report_individually(
                        &mut self.diagnostics,
                        &part.name,
                        codes::OBJECT_WITHOUT_PART,
                        Severity::Warning,
                        || {
                            Ok((
                                Some(positions.element(budget, row)?),
                                Some(root_id(budget, node_kind, &name)?),
                                if kind == PartKind::Module {
                                    format!(
                                        "The navigation pane names this VBA module and the package holds no part for it. \
                                         {UNREAD_VBA_MODULE}"
                                    )
                                    .into()
                                } else {
                                    std::borrow::Cow::Borrowed(
                                        "The navigation pane names this object and the package holds no part for it. \
                                         A hidden query was observed to be left out of a package this way.",
                                    )
                                },
                            ))
                        },
                    )?;
                    unlisted += usize::from(!listed && kind == PartKind::Module);
                    self.budget.push(
                        &mut self.inventory.navigation_pane.named_with_no_part,
                        NamedObject {
                            name: name.clone(),
                            kind,
                        },
                    )?;
                    let position = self.next_position(list);
                    self.keep_refusal(
                        list,
                        NotRead::new(codes::OBJECT_WITHOUT_PART, Some(name.clone()), position),
                    )?;
                    self.remember_body(kind, &name, ObjectBody::PaneOnly)?;
                }
                Some(NavigationEntry::Unknown {
                    type_code,
                    has_matching_part,
                }) => {
                    let name = self.budget.keep(&name)?;
                    let listed = try_report_individually(
                        &mut self.diagnostics,
                        &part.name,
                        codes::UNKNOWN_OBJECT_TYPE,
                        Severity::Warning,
                        || {
                            let message = if type_code.is_none() {
                                "The navigation pane's object type code is absent or not a number."
                            } else {
                                "The navigation pane states an unknown object type code."
                            };
                            Ok((
                                Some(positions.element(budget, row)?),
                                Some(root_id(budget, kind::OBJECT, &name)?),
                                if has_matching_part {
                                    std::borrow::Cow::Borrowed(message)
                                } else {
                                    format!("{message} {UNKNOWN_PANE_MODULE}").into()
                                },
                            ))
                        },
                    )?;
                    unlisted += usize::from(!listed && !has_matching_part);
                    self.budget.push(
                        &mut self.inventory.navigation_pane.type_codes_not_known,
                        UnknownObjectType {
                            name,
                            type_code,
                            has_matching_part,
                        },
                    )?;
                }
                None => {}
            }
        }
        let unchecked_shape = data.is_none() || multiple || other_elements;
        if unchecked_shape || unlisted != 0 {
            report(
                &mut self.diagnostics,
                &part.name,
                codes::NAVIGATION_PANE_UNCHECKED,
                Severity::Warning,
                || {
                    let missing = if data.is_none() {
                        "The navigation pane part has no `root/dataroot` element. "
                    } else {
                        ""
                    };
                    let multiple = if multiple {
                        "The navigation pane part has more than one `dataroot`; only the first was read. "
                    } else {
                        ""
                    };
                    let other = if other_elements {
                        "The navigation pane part has elements under `dataroot` that the tool does not recognize; they were not read. "
                    } else {
                        ""
                    };
                    let message = if unlisted == 0 {
                        format!("{missing}{multiple}{other}{UNREAD_PANE_MODULES}")
                    } else {
                        let count = if unlisted == 1 {
                            "1 pane row that may name a module without a part was not listed as an individual finding"
                                .to_owned()
                        } else {
                            format!(
                                "{unlisted} pane rows that may name a module without a part were not listed as individual findings"
                            )
                        };
                        if unchecked_shape {
                            format!("{missing}{multiple}{other}{count}. {UNREAD_PANE_MODULES}")
                        } else {
                            format!("{count}; calls to those modules' functions may be admitted.")
                        }
                    };
                    (None, None, message)
                },
            )?;
        }
        Ok(())
    }
}

fn claim_companion(
    owners: &mut BTreeMap<Kept, usize>,
    target: &Kept,
    owner: usize,
    part: &Part,
    id: &NodeId,
    warning: &'static str,
    diagnostics: &mut Reports<'_>,
) -> Result<(), Spent> {
    let budget = diagnostics.budget();
    budget.ordered_probe(owners.len(), target.len())?;
    match owners.entry(target.clone()) {
        Entry::Vacant(entry) => {
            budget.record::<(Kept, usize)>()?;
            entry.insert(owner);
            Ok(())
        }
        Entry::Occupied(_) => report(
            diagnostics,
            &part.name,
            codes::OBJECT_METADATA,
            Severity::Warning,
            || (None, Some(id.clone()), warning),
        ),
    }
}
