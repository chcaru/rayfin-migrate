use std::{fs::Metadata, rc::Rc};

use rfm_ir::SourceLocation;

use crate::budget::{At, Budget};
use crate::decode::{Scan, Use, location, scan};
use crate::error::Reason;
use crate::inventory::{
    Disposition, Ignore, InventoryCounts, ModelCatalog, ModelColumn, ModelContext,
    ModelContextKind, ModelDatabase, ModelDefinition, ModelHierarchy, ModelLevel, ModelMeasure,
    ModelPartition, ModelRelationship, ModelTable, ModelTableRef,
};
use crate::json::{Failure, Json};
use crate::order::{self, Named, Names};
use crate::project::{Directory, DirectoryParts, Reader};
use crate::read::path_bound;
use crate::{Error, List, ModelBinding, Text};

pub(crate) mod attested;
mod binding;
mod definition;
mod keys;
pub(crate) use binding::Binder;

const PBISM: &[&str] = &[
    "https://developer.microsoft.com/json-schemas/fabric/item/semanticModel/definitionProperties/1.0.0/schema.json",
];

pub(crate) fn inspect(
    reader: &mut Reader<'_>,
    scan: &mut Scan,
    binding: &ModelBinding,
    counts: &mut InventoryCounts,
) -> Result<Option<ModelCatalog>, Error> {
    let ModelBinding::Local { path, present } = binding else {
        counts.external += 1;
        return Ok(None);
    };
    let mut local = Local { reader, scan };
    if !present {
        local.exclude(path, Reason::Reference)?;
        return Ok(None);
    }
    let model = match local.read(path) {
        Err(error) if path_bound(error.reason()) => empty_model(local.unopened(path, error)?),
        model => model?,
    };
    counts.not_read += u64::from(!model.status.read);
    let b = &local.reader.budget;
    for table in b.visits(model.tables.iter()) {
        let table = table?;
        counts.model_tables += u64::from(table.status.read);
        counts.not_read += u64::from(!table.status.read);
        for column in b.visits(table.columns.iter()) {
            let read = column?.status.read;
            counts.model_columns += u64::from(read);
            counts.not_read += u64::from(!read);
        }
        for measure in b.visits(table.measures.iter()) {
            let read = measure?.status.read;
            counts.model_measures += u64::from(read);
            counts.not_read += u64::from(!read);
        }
        for hierarchy in b.visits(table.hierarchies.iter()) {
            let hierarchy = hierarchy?;
            count_status(counts, &hierarchy.status, |c| &mut c.model_hierarchies);
            for level in b.visits(hierarchy.levels.iter()) {
                count_status(counts, &level?.status, |c| &mut c.model_levels);
            }
        }
        for partition in b.visits(table.partitions.iter()) {
            count_status(counts, &partition?.status, |c| &mut c.model_partitions);
        }
    }
    for relationship in b.visits(model.relationships.iter()) {
        count_status(counts, &relationship?.status, |c| {
            &mut c.model_relationships
        });
    }
    for context in b.visits(model.context.iter()) {
        count_status(counts, &context?.status, |c| &mut c.model_context);
    }
    Ok(Some(model))
}

fn empty_model(status: Disposition) -> ModelCatalog {
    ModelCatalog {
        status,
        database: None,
        definition: None,
        tables: List::default(),
        relationships: List::default(),
        context: List::default(),
    }
}

fn count_status(
    counts: &mut InventoryCounts,
    status: &Disposition,
    count: impl FnOnce(&mut InventoryCounts) -> &mut u64,
) {
    if status.read {
        *count(counts) += 1;
    } else {
        counts.not_read += 1;
    }
}

struct Local<'a, 'root> {
    reader: &'a mut Reader<'root>,
    scan: &'a mut Scan,
}

impl Local<'_, '_> {
    fn read(&mut self, path: &Text) -> Result<ModelCatalog, Error> {
        let metadata = self.reader.child(path, "definition.pbism")?;
        let directory = self.reader.child(path, "definition")?;
        let tmsl = self.reader.child(path, "model.bim")?;
        let mut out = empty_model(Disposition {
            read: true,
            refused_by: None,
            position: location(&self.reader.budget, path)?,
        });
        let have_definition = self.probe(&directory, &mut out.status)?;
        let have_tmsl = self.probe(&tmsl, &mut out.status)?.is_some();
        self.model_siblings(path)?;
        if have_tmsl {
            self.exclude(&tmsl, Reason::Layout)?;
            if have_definition.is_some() {
                self.exclude(&directory, Reason::Layout)?;
            }
            out.status.refuse(Reason::Layout.code());
            return Ok(out);
        }
        if !out.status.read {
            return Ok(out);
        }
        let header = self.header(metadata)?;
        inherit(&mut out.status, &header);
        if have_definition.is_some_and(|meta| !meta.is_dir()) {
            self.exclude(&directory, Reason::Layout)?;
            out.status.refuse(Reason::Layout.code());
            return Ok(out);
        }

        let db_path = self.reader.child(&directory, "database.tmdl")?;
        if let Some((db, status)) =
            self.required_tmdl(&db_path, header.read, definition::database)?
        {
            inherit(&mut out.status, &status);
            out.database = Some(ModelDatabase {
                status,
                name: db.name,
                compatibility_level: db.compatibility_level,
            });
        }
        let model_path = self.reader.child(&directory, "model.tmdl")?;
        if let Some((model, status)) =
            self.required_tmdl(&model_path, header.read, definition::definition)?
        {
            inherit(&mut out.status, &status);
            out.definition = Some(ModelDefinition {
                status,
                name: model.name,
                culture: model.culture,
                default_mode: model.default_mode,
                table_order: model.table_order,
            });
        }
        if !header.read {
            return Ok(out);
        }
        let tables = self.reader.child(&directory, "tables")?;
        out.tables = self.tables(&tables, &out.status)?;
        if let Some(model) = out.definition.as_mut().filter(|_| out.status.read) {
            self.order_tables(&mut out.tables, model)?;
            inherit(&mut out.status, &model.status);
        }
        self.definition_siblings(&directory, &mut out)?;
        Ok(out)
    }

    fn probe(&mut self, path: &Text, owner: &mut Disposition) -> Result<Option<Metadata>, Error> {
        match self.reader.meta(path) {
            Ok(meta) => Ok(meta),
            Err(error) => {
                inherit(owner, &self.unopened(path, error)?);
                Ok(None)
            }
        }
    }

    fn header(&mut self, path: Text) -> Result<Disposition, Error> {
        let part = match self.reader.read_pinned(path.clone(), PBISM, None) {
            Ok(part) => part,
            Err(error) => return self.unopened(&path, error),
        };
        if let Err(failure) = tmdl_version(&self.reader.budget, &part.json) {
            let error = self.reader.json_error(&path, failure.at_path("/version"));
            return self.unopened(&path, error);
        }
        let (_, status) = scan(&self.reader.budget, self.scan, &part, |d, node| {
            d.classify(node, "", &["$schema", "version", "settings"], &[], &[])?;
            if let Some(settings) = node
                .get(d.b, "settings")?
                .filter(|settings| settings.present())
            {
                const IGNORE: &[(&str, Ignore)] = &[
                    ("qnaEnabled", Ignore::EditorOrPanePresentation),
                    (
                        "qnaLsdlSharingPermissions",
                        Ignore::EditorOrPanePresentation,
                    ),
                ];
                d.recover_child(settings, "/settings", |d| {
                    d.classify(settings, "/settings", &[], IGNORE, &[])
                })?;
            }
            Ok(())
        })?;
        self.scan.list_refusal(&self.reader.budget, &status)?;
        Ok(status)
    }

    fn part<T: Default>(
        &mut self,
        path: &Text,
        read: impl FnOnce(
            &mut definition::Decoder<'_>,
            &[crate::tmdl::Row<'_>],
            &mut Disposition,
        ) -> Result<T, Error>,
    ) -> Result<(T, Disposition), Error> {
        let bytes = match self.reader.read_bytes(path) {
            Ok(bytes) => bytes,
            Err(error) => return Ok((T::default(), self.unopened(path, error)?)),
        };
        self.reader.record(path, &bytes)?;
        let b = &self.reader.budget;
        let rows = match crate::tmdl::parse(&bytes, b, self.reader.limits()) {
            Ok(rows) => rows,
            Err(failure) => {
                let error = self.reader.part_error(path, failure.reason, failure.at, "");
                return Ok((T::default(), self.unopened(path, error)?));
            }
        };
        let doc = b.document(path)?.ok_or(Reason::UnsafePath)?;
        let mut status = Disposition {
            read: true,
            refused_by: None,
            position: b.location(&doc, At::START, "")?,
        };
        #[cfg(test)]
        let prior_units = self.scan.coverage.tmdl.total;
        let mut decoder = definition::Decoder {
            b,
            scan: self.scan,
            doc: &doc,
        };
        let data = read(&mut decoder, &rows, &mut status)?;
        #[cfg(test)]
        self.scan
            .record_part_units(path, self.scan.coverage.tmdl.total - prior_units);
        self.scan.part(if status.read {
            Use::Read
        } else {
            Use::Unhandled
        });
        self.scan.list_refusal(b, &status)?;
        Ok((data, status))
    }

    fn required_tmdl<T: Default>(
        &mut self,
        path: &Text,
        supported_header: bool,
        read: impl FnOnce(
            &mut definition::Decoder<'_>,
            &[crate::tmdl::Row<'_>],
            &mut Disposition,
        ) -> Result<T, Error>,
    ) -> Result<Option<(T, Disposition)>, Error> {
        if supported_header {
            return self.part(path, read).map(Some);
        }
        let error = match self.reader.meta(path) {
            Ok(Some(meta)) if meta.is_file() => return Ok(None),
            Ok(_) => self
                .reader
                .part_error(path, Reason::Unavailable, At::START, ""),
            Err(error) => error,
        };
        Ok(Some((T::default(), self.unopened(path, error)?)))
    }

    fn unopened(&mut self, path: &str, error: Error) -> Result<Disposition, Error> {
        let status = self.scan.unopened(self.reader, path, error)?;
        self.scan.list_refusal(&self.reader.budget, &status)?;
        Ok(status)
    }

    fn exclude(&mut self, path: &str, reason: Reason) -> Result<(), Error> {
        self.scan.coverage.unscanned += 1;
        self.scan
            .exclude(&self.reader.budget, path, None, Some(reason))
    }

    fn editor_or_unknown(&mut self, path: &Text, name: &str) -> Result<(), Error> {
        if matches!(
            name,
            ".pbi" | ".platform" | "diagramLayout.json" | "DAXQueries" | "TMDLScripts"
        ) {
            self.scan
                .exclude(&self.reader.budget, path, Some(Ignore::EditorState), None)
        } else {
            self.exclude(path, Reason::Unhandled)
        }
    }

    fn model_siblings(&mut self, folder: &Text) -> Result<(), Error> {
        let names = self.reader.names(folder, DirectoryParts::FixedNames)?;
        for (name, ()) in names.iter() {
            self.reader.budget.step(1)?;
            if !matches!(
                name.as_str(),
                "definition.pbism" | "definition" | "model.bim"
            ) {
                let path = self.reader.child(folder, name)?;
                self.editor_or_unknown(&path, name)?;
            }
        }
        Ok(())
    }

    fn definition_siblings(
        &mut self,
        folder: &Text,
        model: &mut ModelCatalog,
    ) -> Result<(), Error> {
        let names = self.reader.names(folder, DirectoryParts::FixedNames)?;
        for (name, ()) in names.iter() {
            self.reader.budget.step(1)?;
            if matches!(name.as_str(), "database.tmdl" | "model.tmdl" | "tables") {
                continue;
            }
            let path = self.reader.child(folder, name)?;
            let directory_kind = match name.as_str() {
                "roles" => Some(ModelContextKind::Role),
                "cultures" => Some(ModelContextKind::Culture),
                "perspectives" => Some(ModelContextKind::Perspective),
                _ => None,
            };
            if let Some(kind) = directory_kind {
                let mut entries = List::default();
                let Some(parts) = self.parts(&path)? else {
                    continue;
                };
                for (part, ()) in parts.iter() {
                    self.reader.budget.step(1)?;
                    let child = self.reader.child(&path, part)?;
                    if model.status.read && tmdl_suffix(part) {
                        let (items, _) =
                            self.part(&child, |d, rows, _| definition::context(d, rows, kind))?;
                        self.append_context(&mut entries, items)?;
                    } else {
                        self.deferred(&child, part, &model.status)?;
                    }
                }
                unique(&self.reader.budget, self.scan, &mut entries, false)?;
                self.append_context(&mut model.context, entries)?;
            } else if name.as_str() == "relationships.tmdl" {
                if !model.status.read {
                    self.deferred(&path, name, &model.status)?;
                    continue;
                }
                let (mut relationships, _) = self.part(&path, definition::relationships)?;
                order_named(&self.reader.budget, self.scan, &mut relationships)?;
                self.check_relationships(model, &mut relationships)?;
                model.relationships = relationships;
            } else if let Some(kind) = context_file(name) {
                if !model.status.read {
                    self.deferred(&path, name, &model.status)?;
                    continue;
                }
                let (mut entries, _) =
                    self.part(&path, |d, rows, _| definition::context(d, rows, kind))?;
                unique(&self.reader.budget, self.scan, &mut entries, false)?;
                self.append_context(&mut model.context, entries)?;
            } else if matches!(
                name.as_str(),
                "functions.tmdl" | "hierarchies.tmdl" | "hierarchies"
            ) {
                self.exclude(&path, Reason::Unsupported)?;
            } else {
                self.editor_or_unknown(&path, name)?;
            }
        }
        self.reader.budget.sort(
            &mut model.context,
            |entry| entry.name.len() + order::document_name(&entry.status).len(),
            |a, b| {
                (
                    a.kind,
                    &a.name,
                    order::document_name(&a.status),
                    start(&a.status),
                )
                    .cmp(&(
                        b.kind,
                        &b.name,
                        order::document_name(&b.status),
                        start(&b.status),
                    ))
            },
        )?;
        Ok(())
    }

    fn append_context(
        &self,
        entries: &mut List<ModelContext>,
        items: List<ModelContext>,
    ) -> Result<(), Error> {
        let b = &self.reader.budget;
        for entry in b.visits(items) {
            b.list_push(entries, entry?)?;
        }
        Ok(())
    }

    fn check_relationships(
        &mut self,
        model: &ModelCatalog,
        relationships: &mut List<ModelRelationship>,
    ) -> Result<(), Error> {
        let b = &self.reader.budget;
        let keys = keys::Keys::index(b, model)?;
        for entry in b.visits(relationships.iter_mut()) {
            let relation = entry?;
            for endpoint in [&relation.from_column, &relation.to_column]
                .into_iter()
                .flatten()
            {
                let table = endpoint.table.as_ref().ok_or(Reason::CoverageInvariant)?;
                if let Err(reason) = keys.column(b, model, table, &endpoint.column)? {
                    reject_target(
                        b,
                        self.scan,
                        &mut relation.status,
                        &endpoint.position,
                        reason,
                    )?;
                }
            }
        }
        Ok(())
    }

    fn parts(&mut self, dir: &Text) -> Result<Option<Rc<Directory>>, Error> {
        match self.reader.names(dir, DirectoryParts::FixedNames) {
            Ok(names) => Ok(Some(names)),
            Err(error) => {
                self.unopened(dir, error)?;
                Ok(None)
            }
        }
    }

    fn deferred(&mut self, path: &Text, name: &str, owner: &Disposition) -> Result<(), Error> {
        if tmdl_suffix(name) {
            self.scan
                .exclude_inheriting(&self.reader.budget, path, owner)
        } else {
            self.editor_or_unknown(path, name)
        }
    }

    fn tables(&mut self, folder: &Text, owner: &Disposition) -> Result<List<ModelTable>, Error> {
        let mut tables = List::default();
        let Some(parts) = self.parts(folder)? else {
            return Ok(tables);
        };
        for (part, ()) in parts.iter() {
            self.reader.budget.step(1)?;
            let path = self.reader.child(folder, part)?;
            if !owner.read || !tmdl_suffix(part) {
                self.deferred(&path, part, owner)?;
                continue;
            }
            let (table, status) = self.part(&path, definition::table)?;
            let mut entry = ModelTable {
                status,
                name: table.name,
                hidden: table.hidden,
                calculation_group: table.calculation_group,
                columns: table.columns,
                measures: table.measures,
                hierarchies: table.hierarchies,
                partitions: table.partitions,
            };
            let b = &self.reader.budget;
            order_named(b, self.scan, &mut entry.columns)?;
            order_named(b, self.scan, &mut entry.measures)?;
            order_named(b, self.scan, &mut entry.hierarchies)?;
            order_named(b, self.scan, &mut entry.partitions)?;
            check_levels(b, self.scan, &mut entry)?;
            b.list_push(&mut tables, entry)?;
        }
        Ok(tables)
    }

    fn order_tables(
        &mut self,
        tables: &mut List<ModelTable>,
        model: &mut ModelDefinition,
    ) -> Result<(), Error> {
        let b = &self.reader.budget;
        let names = unique(b, self.scan, tables, true)?;
        let refs = &mut model.table_order;
        unique(b, self.scan, refs, false)?;
        let mut unread = List::default();
        let mut ranked = List::default();
        for entry in b.visits(std::mem::take(tables)) {
            let table = entry?;
            if table.name.is_none() && !table.status.read {
                let file = table
                    .status
                    .position
                    .document
                    .as_ref()
                    .ok_or(Reason::CoverageInvariant)?;
                b.list_push(&mut unread, b.text(file.as_str())?)?;
            }
            b.list_push(&mut ranked, (None, table))?;
        }
        let mut refusal = None;
        for entry in b.visits(refs.iter_mut().enumerate()) {
            let (rank, reference) = entry?;
            if !reference.status.read {
                continue;
            }
            let key = b.folded_name(&reference.name)?;
            if let Some(index) = order::lookup(b, &names, &key)? {
                let (position, _) = ranked.get_mut(index).ok_or(Reason::CoverageInvariant)?;
                *position = Some(rank);
                continue;
            }
            if unread.is_empty() {
                self.scan
                    .refuse_entry(b, &mut reference.status, Reason::Reference)?;
            } else {
                let reason = Reason::ModelDependency;
                self.scan
                    .issue_with_files(b, reason, &reference.status.position, true, &unread)?;
                reference.status.refuse(reason.code());
            }
            refusal = refusal.or_else(|| reference.status.refused_by.clone());
        }
        if let Some(code) = refusal {
            self.scan.inherit_part_refusal(&mut model.status, code)?;
            self.scan.list_refusal(b, &model.status)?;
        }
        b.sort(
            &mut ranked,
            |(_, table)| {
                order::width(table.name.as_ref()) + order::document_name(&table.status).len()
            },
            |(a, table), (b, other)| {
                a.unwrap_or(usize::MAX)
                    .cmp(&b.unwrap_or(usize::MAX))
                    .then_with(|| table.name.cmp(&other.name))
                    .then_with(|| {
                        order::document_name(&table.status).cmp(order::document_name(&other.status))
                    })
            },
        )?;
        for entry in b.visits(ranked) {
            b.list_push(tables, entry?.1)?;
        }
        Ok(())
    }
}

fn tmdl_version(budget: &Budget, json: &Json) -> Result<(), Failure> {
    let node = json.required(budget, "version")?;
    let version = node.text()?;
    budget
        .work(version.len())
        .map_err(|limit| node.fail(limit.into()))?;
    // The PBISM version describes allowed layouts, separately from its JSON schema.
    let supported = version
        .as_str()
        .split_once('.')
        .is_some_and(|(major, minor)| {
            matches!(major, "4" | "5")
                && !minor.is_empty()
                && minor.bytes().all(|b| b.is_ascii_digit())
        });
    if supported {
        Ok(())
    } else {
        Err(node.fail(Reason::Version))
    }
}

fn context_file(name: &str) -> Option<ModelContextKind> {
    if name == "expressions.tmdl" {
        Some(ModelContextKind::Expression)
    } else if name.eq_ignore_ascii_case("dataSources.tmdl") {
        Some(ModelContextKind::DataSource)
    } else {
        None
    }
}

fn check_levels(b: &Budget, scan: &mut Scan, table: &mut ModelTable) -> Result<(), Error> {
    if table.hierarchies.is_empty() {
        return Ok(());
    }
    let columns = keys::names(b, &table.columns)?;
    let table_name = table
        .name
        .as_ref()
        .map(|name| b.folded_name(name))
        .transpose()?;
    for hierarchy in b.visits(table.hierarchies.iter_mut()) {
        let hierarchy = hierarchy?;
        unique(b, scan, &mut hierarchy.levels, false)?;
        for entry in b.visits(hierarchy.levels.iter_mut()) {
            let level = entry?;
            if let Some(column) = &level.column {
                let qualifier = column
                    .table
                    .as_ref()
                    .map(|name| b.folded_name(name))
                    .transpose()?;
                let target = if qualifier.is_none() || qualifier == table_name {
                    keys::lookup(b, &columns, &table.columns, &column.column, |column| {
                        &column.status
                    })?
                } else {
                    Err(keys::Unresolved::Missing)
                };
                if let Err(reason) = target {
                    reject_target(b, scan, &mut level.status, &column.position, reason)?;
                }
            }
        }
    }
    Ok(())
}

fn reject_target(
    b: &Budget,
    scan: &mut Scan,
    owner: &mut Disposition,
    position: &SourceLocation,
    reason: keys::Unresolved,
) -> Result<(), Error> {
    let code = match reason {
        keys::Unresolved::Missing | keys::Unresolved::Ambiguous => {
            scan.issue(b, Reason::Reference, position, owner.read)?;
            Reason::Reference.code()
        }
        keys::Unresolved::Refused(code) => code,
    };
    owner.refuse(code);
    Ok(())
}

fn tmdl_suffix(name: &str) -> bool {
    name.as_bytes()
        .last_chunk::<5>()
        .is_some_and(|suffix| suffix.eq_ignore_ascii_case(b".tmdl"))
}

fn inherit(owner: &mut Disposition, part: &Disposition) {
    if let Some(code) = &part.refused_by {
        owner.refuse(code.clone());
    }
}

fn start(status: &Disposition) -> u64 {
    status.position.span.start
}

impl Named for ModelTable {
    fn name(&self) -> Option<&Text> {
        self.name.as_ref()
    }

    fn disposition(&mut self) -> &mut Disposition {
        &mut self.status
    }
}

macro_rules! named {
    ($($kind:ident),+) => {
        $(impl Named for $kind {
            fn name(&self) -> Option<&Text> { Some(&self.name) }
            fn disposition(&mut self) -> &mut Disposition { &mut self.status }
        }
        impl ModelNamed for $kind {
            fn status(&self) -> &Disposition { &self.status }
        })+
    };
}

trait ModelNamed: Named {
    fn status(&self) -> &Disposition;
}

named!(
    ModelColumn,
    ModelMeasure,
    ModelTableRef,
    ModelHierarchy,
    ModelLevel,
    ModelPartition,
    ModelRelationship,
    ModelContext
);

fn order_named<T: ModelNamed>(
    b: &Budget,
    scan: &mut Scan,
    values: &mut List<T>,
) -> Result<(), Error> {
    unique(b, scan, values, false)?;
    b.sort(
        values,
        |a| order::width(a.name()),
        |a, b| {
            a.name()
                .cmp(&b.name())
                .then_with(|| start(a.status()).cmp(&start(b.status())))
        },
    )?;
    Ok(())
}

fn unique<T: Named>(
    b: &Budget,
    scan: &mut Scan,
    items: &mut List<T>,
    part: bool,
) -> Result<Names, Error> {
    let mut names = Names::default();
    for i in 0..items.len() {
        b.step(1)?;
        let Some(name) = items.get(i).and_then(Named::name) else {
            continue;
        };
        let key = b.folded_name(name)?;
        if let Some(first) = names.get(b, &key)?.copied() {
            names.insert(b, key, None)?;
            for index in first.into_iter().chain([i]) {
                let status = items
                    .get_mut(index)
                    .ok_or(Reason::CoverageInvariant)?
                    .disposition();
                if part {
                    let was_read = status.read;
                    scan.reject(b, status, Reason::Duplicate)?;
                    if was_read {
                        scan.list_refusal(b, status)?;
                    }
                } else {
                    scan.refuse_entry(b, status, Reason::Duplicate)?;
                }
            }
        } else {
            names.insert(b, key, Some(i))?;
        }
    }
    Ok(names)
}
