use rfm_ir::{DiagnosticCode, DocumentPath, NodeId, NodeKind, Severity};
use roxmltree::Node;

use crate::diagnose::{Reports, report, root_id};
use crate::working::{BTreeMap, BTreeSet};
use crate::{Part, PartKind, codes, document_path, kind, xml};
use rfm_bounded::budget::{Budget, Kept, Spent};

const OBJECTS_DIR: &str = "template/database/objects/";
const OBJECT_RELS_DIR: &str = "template/database/objects/_rels/";
pub(crate) const METADATA: &str =
    "http://schemas.microsoft.com/office/access/2005/04/template/object-metadata";
pub(crate) const TABLE_DATA: &str =
    "http://schemas.microsoft.com/office/access/2005/04/template/table-data";
pub(crate) const DATA_MACROS: &str =
    "http://schemas.microsoft.com/office/2007/relationships/DataMacros";

#[derive(Default)]
pub(crate) struct ObjectParts {
    metadata: BTreeMap<Kept, Metadata>,
    targets: BTreeMap<Kept, Targets>,
    ids: BTreeSet<NodeId>,
    next_suffix: BTreeMap<NodeId, usize>,
}

pub(crate) enum Metadata {
    Read { kind: Kept, name: Kept },
    Refused(DiagnosticCode),
}

#[derive(Default)]
pub(crate) struct Targets {
    metadata: Option<Kept>,
    pub(crate) rows: Option<Kept>,
    pub(crate) data_macro: Option<Kept>,
}

impl ObjectParts {
    pub(crate) fn read_metadata(
        &mut self,
        budget: &Budget,
        part: &str,
        root: Node<'_, '_>,
    ) -> Result<(), Spent> {
        if !xml::is(root, Some(METADATA), "AccessObject") {
            return Ok(());
        }
        if let (Some(kind), Some(name)) = (
            xml::child_text(budget, root, "Type")?,
            xml::child_text(budget, root, "Name")?,
        ) {
            budget.record::<(Kept, Metadata)>()?;
            budget.ordered_probe(self.metadata.len(), part.len())?;
            self.metadata.insert(
                budget.keep(part)?,
                Metadata::Read {
                    kind: budget.keep(&kind)?,
                    name: budget.keep(&name)?,
                },
            );
        }
        Ok(())
    }

    pub(crate) fn refuse_metadata(
        &mut self,
        budget: &Budget,
        part: &str,
        code: DiagnosticCode,
    ) -> Result<(), Spent> {
        budget.record::<(Kept, Metadata)>()?;
        budget.ordered_probe(self.metadata.len(), part.len())?;
        self.metadata
            .insert(budget.keep(part)?, Metadata::Refused(code));
        Ok(())
    }

    pub(crate) fn read_targets(
        &mut self,
        budget: &Budget,
        part: &str,
        root: Node<'_, '_>,
    ) -> Result<(), Spent> {
        budget.work(part.len())?;
        let Some(file) = relationship_owner(part) else {
            return Ok(());
        };
        if !xml::is(root, Some(xml::PACKAGE_REL), "Relationships") {
            return Ok(());
        }
        let mut targets = Targets::default();
        for relation in
            xml::named_children(budget, Some(root), Some(xml::PACKAGE_REL), "Relationship")
        {
            let relation = relation?;
            let slot = match xml::attr(budget, relation, "Type")? {
                Some(METADATA) => &mut targets.metadata,
                Some(TABLE_DATA) => &mut targets.rows,
                Some(DATA_MACROS) => &mut targets.data_macro,
                _ => continue,
            };
            if let Some(target) = xml::attr(budget, relation, "Target")?
                && let Some(target) = document_path(budget, target)?
            {
                *slot = Some(
                    budget.keep_with(OBJECTS_DIR.len() + target.as_str().len(), || {
                        format!("{OBJECTS_DIR}{target}").into()
                    })?,
                );
            }
        }
        budget.record::<(Kept, Targets)>()?;
        budget.ordered_probe(self.targets.len(), OBJECTS_DIR.len() + file.len())?;
        self.targets.insert(
            budget.keep_with(OBJECTS_DIR.len() + file.len(), || {
                format!("{OBJECTS_DIR}{file}").into()
            })?,
            targets,
        );
        Ok(())
    }

    pub(crate) fn targets(&self, budget: &Budget, part: &Part) -> Result<Option<&Targets>, Spent> {
        budget.ordered_probe(self.targets.len(), part.name.as_str().len())?;
        Ok(self.targets.get(part.name.as_str()))
    }

    pub(crate) fn metadata(
        &self,
        budget: &Budget,
        part: &Part,
    ) -> Result<Option<&Metadata>, Spent> {
        let Some(kind) = metadata_kind(part.kind) else {
            return Ok(None);
        };
        let Some(metadata) = self
            .targets(budget, part)?
            .and_then(|targets| targets.metadata.as_ref())
        else {
            return Ok(None);
        };
        budget.ordered_probe(self.metadata.len(), metadata.len())?;
        Ok(self
            .metadata
            .get(metadata)
            .filter(|metadata| match metadata {
                Metadata::Read { kind: actual, .. } => actual.as_str() == kind,
                Metadata::Refused(_) => true,
            }))
    }

    pub(crate) fn assign_id(
        &mut self,
        kind: NodeKind,
        name: &Kept,
        part: &DocumentPath,
        diagnostics: &mut Reports<'_>,
    ) -> Result<NodeId, Spent> {
        let budget = diagnostics.budget();
        let id = root_id(budget, kind, name)?;
        budget.ordered_probe(self.ids.len(), id.as_str().len())?;
        if !self.ids.contains(&id) {
            budget.ordered_probe(self.ids.len(), id.as_str().len())?;
            budget.record::<NodeId>()?;
            budget.charge_text(id.as_str().len())?;
            self.ids.insert(id.clone());
            return Ok(id);
        }
        budget.ordered_probe(self.next_suffix.len(), id.as_str().len())?;
        budget.work(id.as_str().len())?;
        let next = budget.entry(&mut self.next_suffix, id.clone())?;
        if *next == 0 {
            budget.charge_text(id.as_str().len())?;
            *next = 2;
        }
        let id = loop {
            budget.step(1)?;
            budget.work(name.len())?;
            let candidate = root_id(
                budget,
                kind,
                &budget.keep(&format!("{}~{next}", name.as_str()))?,
            )?;
            *next += 1;
            budget.ordered_probe(self.ids.len(), candidate.as_str().len())?;
            if !self.ids.contains(&candidate) {
                budget.ordered_probe(self.ids.len(), candidate.as_str().len())?;
                budget.record::<NodeId>()?;
                budget.charge_text(candidate.as_str().len())?;
                self.ids.insert(candidate.clone());
                break candidate;
            }
        };
        report(
            diagnostics,
            part,
            codes::DUPLICATE_OBJECT,
            Severity::Warning,
            || {
                (
                    None,
                    Some(id.clone()),
                    "Another object of this kind has the same name. The later node id has a suffix.",
                )
            },
        )?;
        Ok(id)
    }
}

pub(crate) fn relationship_owner(part: &str) -> Option<&str> {
    let file = part.strip_prefix(OBJECT_RELS_DIR)?.strip_suffix(".rels")?;
    (!file.is_empty() && !file.contains('/')).then_some(file)
}

pub(crate) fn is_metadata(part: &Part) -> bool {
    part.kind == PartKind::ObjectProperties && part.name.as_str().ends_with("_Metadata.xml")
}

fn metadata_kind(kind: PartKind) -> Option<&'static str> {
    Some(match kind {
        PartKind::Table => "Table",
        PartKind::LinkedTable => "Link",
        PartKind::Query => "Query",
        PartKind::Form => "Form",
        PartKind::Report => "Report",
        PartKind::Macro => "Macro",
        PartKind::Module => "Module",
        _ => return None,
    })
}

pub(crate) fn node_kind(kind: PartKind) -> Option<NodeKind> {
    Some(match kind {
        PartKind::Table => kind::TABLE,
        PartKind::LinkedTable => kind::LINK,
        PartKind::Query => kind::QUERY,
        PartKind::Form => kind::FORM,
        PartKind::Report => kind::REPORT,
        PartKind::Macro => kind::MACRO,
        PartKind::Module => kind::MODULE,
        _ => return None,
    })
}

pub(crate) fn navigation_kind(code: i64) -> Option<PartKind> {
    Some(match code {
        1 => PartKind::Table,
        5 => PartKind::Query,
        6 => PartKind::LinkedTable,
        32768 => PartKind::Form,
        32770 => PartKind::Macro,
        32772 => PartKind::Report,
        32775 => PartKind::Module,
        _ => return None,
    })
}

pub(crate) fn is_system_object(name: &str) -> bool {
    name.get(..4)
        .is_some_and(|s| s.eq_ignore_ascii_case("MSys"))
        || name.strip_prefix("f_").is_some_and(|s| {
            s.as_bytes()
                .split_at_checked(32)
                .is_some_and(|(digest, rest)| {
                    rest.starts_with(b"_") && digest.iter().all(u8::is_ascii_hexdigit)
                })
        })
}
