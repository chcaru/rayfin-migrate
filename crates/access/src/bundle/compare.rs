use rfm_ir::{DiagnosticCode, DocumentPath, NodeId, NodeKind, Severity};

use super::{
    Bundle, Error, Field, FindingDetail, ORACLE, ObjectId, ObjectKind, Oracle, QueryNotRunReason,
    ReadFailureObject, Table,
};
use crate::diagnose::{DiagnosticKey, Reports, child_id, report, root_id};
use crate::inventory::{ExternalSource, InventoryEntry, InventoryRead, SqlSource};
use crate::{Kept, KeptMap, Limits, Spent, codes, kind};
use rfm_bounded::budget::Budget;

// Access writes serialization lengths here, not the engine's storage sizes.
const EQUIVALENT_SIZE_PAIRS: [(&str, u64, u32); 4] = [
    ("memo", 536_870_910, 0),
    ("hyperlink", 536_870_910, 0),
    ("oleobject", 1_476_395_008, 0),
    ("replicationid", 38, 16),
];
const KNOWN_EXPORTER_VERSION: [u32; 3] = [1, 0, 0];

struct Comparison<'a> {
    reports: Reports<'a>,
    document: DocumentPath,
    resolved_sql: KeptMap<NodeId, ()>,
}

impl Comparison<'_> {
    fn budget(&self) -> &Budget {
        self.reports.budget()
    }

    fn node(&self, kind: NodeKind, name: &str) -> Result<NodeId, Spent> {
        root_id(self.budget(), kind, &self.budget().keep(name)?)
    }

    fn table_child(&self, item: NodeKind, table: &str, name: &str) -> Result<NodeId, Spent> {
        let parent = self.node(kind::TABLE, table)?;
        child_id(self.budget(), &parent, item, &self.budget().keep(name)?)
    }

    fn emit(
        &mut self,
        node: Option<NodeId>,
        code: DiagnosticCode,
        severity: Severity,
        message: impl AsRef<str>,
    ) -> Result<(), Spent> {
        report(&mut self.reports, &self.document, code, severity, || {
            (None, node, message)
        })
    }

    fn different(&mut self, kind: NodeKind, name: &str, shape: &'static str) -> Result<(), Spent> {
        let node = self.node(kind, name)?;
        self.different_at(node, shape)
    }

    fn different_at(&mut self, node: NodeId, shape: &'static str) -> Result<(), Spent> {
        self.emit(
            Some(node),
            codes::INVENTORY_DIFFERENCE,
            Severity::Error,
            shape,
        )
    }

    fn missing_from_package(
        &mut self,
        kind: NodeKind,
        name: &str,
        hidden: bool,
    ) -> Result<(), Spent> {
        if !hidden {
            return self.different(kind, name, "object");
        }
        let node = self.node(kind, name)?;
        self.emit(
            Some(node),
            codes::HIDDEN_ENGINE_OBJECT,
            Severity::Info,
            "The engine lists a hidden object absent from the package.",
        )
    }

    fn named<'a, P, E: Copy>(
        &mut self,
        package: impl IntoIterator<Item = (&'a str, P)>,
        engine: impl IntoIterator<Item = (&'a str, E)>,
        mut visit: impl FnMut(&mut Self, &'a str, Option<P>, Option<E>) -> Result<(), Spent>,
    ) -> Result<(), Spent> {
        let mut by_name = KeptMap::default();
        for item in self.budget().visits(engine) {
            let (name, value) = item?;
            self.budget().ordered_probe(by_name.len(), name.len() + 1)?;
            self.budget().insert(&mut by_name, name, Some(value))?;
        }
        for (name, value) in package {
            self.budget().step(1)?;
            self.budget().ordered_probe(by_name.len(), name.len() + 1)?;
            let engine = by_name.get_mut(name).and_then(Option::take);
            visit(self, name, Some(value), engine)?;
        }
        for (&name, &engine) in by_name.iter() {
            self.budget().step(1)?;
            if engine.is_some() {
                visit(self, name, None, engine)?;
            }
        }
        Ok(())
    }

    fn names<'a>(
        &mut self,
        kind: NodeKind,
        package: impl IntoIterator<Item = &'a str>,
        engine: impl IntoIterator<Item = &'a str>,
    ) -> Result<(), Spent> {
        self.named(
            package.into_iter().map(|name| (name, ())),
            engine.into_iter().map(|name| (name, ())),
            |this, name, package, engine| {
                if package.is_none() || engine.is_none() {
                    this.different(kind, name, "object")?;
                }
                Ok(())
            },
        )
    }

    fn read_failure(&self, oracle: &Oracle, name: &str, kind: ObjectKind) -> Result<bool, Spent> {
        self.budget().work(name.len())?;
        for finding in self.budget().visits(&oracle.findings) {
            if let FindingDetail::ReadFailed {
                object:
                    ReadFailureObject::Description {
                        name: failed,
                        object_kind,
                    },
                ..
            } = &finding?.detail
                && *object_kind == kind
            {
                self.budget().work(name.len().min(failed.len()))?;
                if failed == name {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }
}

fn entries<'a, T>(
    entries: &'a [InventoryEntry<T>],
    name: impl Fn(&T) -> &Kept + 'a,
) -> impl Iterator<Item = (&'a str, &'a T)> {
    entries.iter().filter_map(move |entry| {
        let object = entry.as_read()?;
        Some((name(object).as_str(), object))
    })
}

pub(super) fn compare(bundle: &mut Bundle, limits: Limits) -> Result<bool, Error> {
    let Bundle {
        oracle,
        package,
        attachment_errors,
        ..
    } = bundle;
    let budget = limits.budget();
    budget.charge(package.inventory.budget_used.bytes)?;
    budget.step(package.inventory.budget_used.steps)?;
    let document = crate::document_path(&budget, ORACLE)?.ok_or(Error::InvalidOracle)?;
    let mut state = Comparison {
        reports: Reports::new(&budget),
        document,
        resolved_sql: KeptMap::default(),
    };
    let inventory = &mut package.inventory;
    for (&(id, i), error) in attachment_errors.iter() {
        let table = &oracle.tables[id.ordinal() as usize - 1];
        let field = &table.fields[i];
        let node = state.table_child(kind::FIELD, &table.name, &field.name)?;
        state.emit(
            Some(node),
            codes::DAMAGED_ATTACHMENT_PART,
            Severity::Error,
            error.to_string(),
        )?;
    }
    state.named(
        entries(&inventory.tables, |table| &table.name),
        oracle
            .tables
            .iter()
            .map(|table| (table.name.as_str(), table)),
        |state, name, packaged, engine| {
            match (packaged, engine) {
                (Some(packaged), Some(engine)) => compare_table(state, packaged, engine, oracle)?,
                (None, Some(engine)) => {
                    state.missing_from_package(kind::TABLE, name, engine.hidden == Some(true))?
                }
                (Some(_), None) if !state.read_failure(oracle, name, ObjectKind::Table)? => {
                    state.different(kind::TABLE, name, "object")?;
                }
                _ => {}
            }
            Ok(())
        },
    )?;
    state.names(
        kind::LINK,
        entries(&inventory.linked_tables, |link| &link.name).map(|(name, _)| name),
        oracle.links.iter().map(|link| link.name.as_str()),
    )?;
    state.names(
        kind::FORM,
        entries(&inventory.forms, |form| &form.name).map(|(name, _)| name),
        oracle.forms.iter().map(String::as_str),
    )?;
    state.names(
        kind::REPORT,
        entries(&inventory.reports, |report| &report.design.name).map(|(name, _)| name),
        oracle.reports.iter().map(String::as_str),
    )?;
    state.names(
        kind::MACRO,
        entries(&inventory.macros, |object| &object.name).map(|(name, _)| name),
        oracle.macros.iter().map(String::as_str),
    )?;
    state.names(
        kind::MODULE,
        entries(&inventory.modules, |object| &object.name).map(|(name, _)| name),
        oracle.modules.iter().map(String::as_str),
    )?;
    state.named(
        inventory.relationships.iter().map(|r| (r.name.as_str(), r)),
        oracle.relationships.iter().map(|r| (r.name.as_str(), r)),
        |state, name, package, engine| {
            let (Some(package), Some(engine)) = (package, engine) else {
                return state.different(kind::RELATIONSHIP, name, "object");
            };
            let budget = state.budget();
            budget.work(package.table.len() + package.foreign_table.len())?;
            let fields = matching_keys(budget, &package.fields, &engine.fields, |p, e| {
                [
                    (p.column.as_str(), e.name.as_str()),
                    (p.foreign_column.as_str(), e.foreign_name.as_str()),
                ]
            })?;
            if package.table.as_str() != engine.table
                || package.foreign_table.as_str() != engine.foreign_table
                || !fields
            {
                state.different(kind::RELATIONSHIP, name, "relationship fields")?;
            }
            if package.enforced != engine.enforced
                || package.cascade_update != engine.cascade_update
                || package.cascade_delete != engine.cascade_delete
            {
                state.different(kind::RELATIONSHIP, name, "relationship cascades")?;
            }
            Ok(())
        },
    )?;
    let mut statements = KeptMap::default();
    state.named(
        inventory
            .queries
            .iter()
            .enumerate()
            .filter_map(|(offset, entry)| {
                entry
                    .as_read()
                    .map(|q| (q.name.as_str(), (offset, q.sql_source)))
            }),
        oracle.queries.iter().map(|q| (q.name.as_str(), q)),
        |state, name, package, engine| {
            match (package, engine) {
                (Some((offset, source)), Some(query)) if !query.sql.is_empty() => {
                    state.budget().insert(&mut statements, offset, query)?;
                    if source == SqlSource::Engine {
                        let node = state.node(kind::QUERY, name)?;
                        state
                            .budget()
                            .ordered_probe(state.resolved_sql.len(), node.as_str().len())?;
                        state
                            .reports
                            .budget()
                            .insert(&mut state.resolved_sql, node, ())?;
                    }
                }
                (None, Some(engine)) => {
                    state.missing_from_package(kind::QUERY, name, engine.hidden == Some(true))?
                }
                (Some(_), None) if !state.read_failure(oracle, name, ObjectKind::Query)? => {
                    state.different(kind::QUERY, name, "object")?;
                }
                _ => {}
            }
            Ok(())
        },
    )?;
    for (&offset, &engine) in statements.iter() {
        budget.step(1)?;
        if let Some(query) = inventory.queries[offset].as_read_mut() {
            let (keyword, parameters) = crate::design::sql_header(&budget, &engine.sql)?;
            let has_connection = engine.connection.is_some();
            let source = if has_connection {
                ExternalSource::External
            } else {
                crate::statement::external_source(&budget, &engine.sql)?
            };
            let external = query.external_source.combine(source);
            inventory
                .counts
                .replace_source(query.external_source, external);
            if query.sql_source == SqlSource::Package {
                inventory.counts.queries_sql_in_package -= 1;
                inventory.counts.queries_sql_from_engine += 1;
            }
            query.sql_source = SqlSource::Engine;
            query.sql = Some(budget.keep(&engine.sql)?);
            query.first_keyword = keyword;
            query.declares_parameters = parameters;
            query.has_connection_string |= has_connection;
            query.external_source = external;
        }
    }
    record_findings(&mut state, oracle)?;
    Ok(merge_diagnostics(state, package, &budget)?)
}

fn compare_table(
    state: &mut Comparison<'_>,
    package: &crate::inventory::Table,
    engine: &Table,
    oracle: &Oracle,
) -> Result<(), Spent> {
    state.named(
        package
            .fields
            .iter()
            .map(|field| (field.name.as_str(), field)),
        engine
            .fields
            .iter()
            .map(|field| (field.name.as_str(), field)),
        |state, name, packaged, engine_field| {
            let (Some(packaged), Some(e)) = (packaged, engine_field) else {
                let node = state.table_child(kind::FIELD, &engine.name, name)?;
                return state.different_at(node, "object");
            };
            let stated = packaged.access_type.as_deref();
            let agree =
                type_code(packaged) == Some(e.type_code) && packaged.auto_number == e.auto_number;
            if stated.is_none() {
                let node = state.table_child(kind::FIELD, &engine.name, name)?;
                state.emit(
                    Some(node),
                    codes::ENGINE_FIELD_TYPE,
                    Severity::Info,
                    format!(
                        "The engine supplies the field's type code ({}).",
                        e.type_code
                    ),
                )?;
            } else if !agree {
                let node = state.table_child(kind::FIELD, &engine.name, name)?;
                state.different_at(node, "field type")?;
            }
            if packaged
                .max_length
                .is_some_and(|size| size_differs(stated, size, e.size, agree))
            {
                let node = state.table_child(kind::FIELD, &engine.name, name)?;
                state.different_at(node, "field size")?;
            }
            if packaged.required != required(e, agree) {
                let node = state.table_child(kind::FIELD, &engine.name, name)?;
                state.different_at(node, "field required")?;
            }
            Ok(())
        },
    )?;
    state.named(
        package.indexes.iter().map(|i| (i.name.as_str(), i)),
        engine.indexes.iter().map(|i| (i.name.as_str(), i)),
        |state, name, packaged, engine_index| {
            match (packaged, engine_index) {
                (Some(p), Some(e)) => {
                    if !matching_keys(state.budget(), &p.fields, &e.fields, |p, e| {
                        [(p.name.as_str(), e.name.as_str())]
                    })? || !p
                        .fields
                        .iter()
                        .zip(&e.fields)
                        .all(|(p, e)| p.descending == e.descending)
                    {
                        let node = state.table_child(kind::INDEX, &engine.name, name)?;
                        state.different_at(node, "index fields")?;
                    }
                    if p.unique != e.unique || p.primary != e.primary {
                        let node = state.table_child(kind::INDEX, &engine.name, name)?;
                        state.different_at(node, "index uniqueness")?;
                    }
                }
                (None, Some(e)) if on_relationship(state.budget(), oracle, engine, e)? => {
                    let node = state.table_child(kind::INDEX, &engine.name, name)?;
                    state.emit(
                        Some(node),
                        codes::ENGINE_RELATIONSHIP_INDEX,
                        Severity::Info,
                        "The engine lists a relationship index absent from the package.",
                    )?;
                }
                _ => {
                    let node = state.table_child(kind::INDEX, &engine.name, name)?;
                    state.different_at(node, "object")?;
                }
            }
            Ok(())
        },
    )
}

fn on_relationship(
    budget: &Budget,
    oracle: &Oracle,
    table: &Table,
    index: &super::Index,
) -> Result<bool, Spent> {
    if !index.foreign {
        return Ok(false);
    }
    for relationship in budget.visits(&oracle.relationships) {
        let relationship = relationship?;
        budget.work(relationship.foreign_table.len().min(table.name.len()))?;
        if relationship.foreign_table == table.name
            && matching_keys(budget, &relationship.fields, &index.fields, |r, i| {
                [(r.foreign_name.as_str(), i.name.as_str())]
            })?
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn matching_keys<P, E, const N: usize>(
    budget: &Budget,
    package: &[P],
    engine: &[E],
    names: impl for<'a> Fn(&'a P, &'a E) -> [(&'a str, &'a str); N],
) -> Result<bool, Spent> {
    if package.len() != engine.len() {
        return Ok(false);
    }
    for pair in budget.visits(package.iter().zip(engine)) {
        let (package, engine) = pair?;
        for (package, engine) in names(package, engine) {
            budget.work(package.len().min(engine.len()))?;
            if package != engine {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

fn type_code(field: &crate::inventory::Field) -> Option<i32> {
    Some(match field.access_type.as_deref()? {
        "yesno" => 1,
        "byte" => 2,
        "integer" => 3,
        "longinteger" | "autonumber" => 4,
        "currency" => 5,
        "single" => 6,
        "double" => 7,
        "datetime" => 8,
        "binary" => 9,
        "text" => 10,
        "oleobject" => 11,
        "memo" | "hyperlink" => 12,
        "replicationid" => 15,
        "decimal" => 20,
        "complex" => match field.complex_type.as_deref()? {
            "MSysComplexType_Attachment" => 101,
            "MSysComplexType_UnsignedByte" => 102,
            "MSysComplexType_Short" => 103,
            "MSysComplexType_Long" => 104,
            "MSysComplexType_IEEESingle" => 105,
            "MSysComplexType_IEEEDouble" => 106,
            "MSysComplexType_GUID" => 107,
            "MSysComplexType_Decimal" => 108,
            "MSysComplexType_Text" => 109,
            _ => return None,
        },
        _ => return None,
    })
}

const fn required(field: &Field, types_agree: bool) -> bool {
    field.required
        || (types_agree && (field.type_code == 1 || (field.type_code == 4 && field.auto_number)))
}

fn size_differs(stated: Option<&str>, package: u64, engine: u32, types_agree: bool) -> bool {
    package != u64::from(engine)
        && !(types_agree
            && stated.is_some_and(|kind| EQUIVALENT_SIZE_PAIRS.contains(&(kind, package, engine))))
}

fn merge_diagnostics(
    mut state: Comparison<'_>,
    package: &mut InventoryRead,
    budget: &Budget,
) -> Result<bool, Spent> {
    state.reports.finish_part(&state.document)?;
    let reported = state.reports.finish()?;
    let differs = reported.by_code.contains_key(&codes::INVENTORY_DIFFERENCE);
    let mut listed = std::mem::take(&mut package.diagnostics).into_vec();
    let suppressed = state.resolved_sql.len();
    for item in budget.visits(&listed) {
        let item = item?;
        if item.code == codes::QUERY_NEEDS_ENGINE
            && let Some(node) = &item.node
        {
            budget.ordered_probe(suppressed, node.as_str().len())?;
        }
    }
    // The package emits at most one engine-SQL request for each readable query.
    listed.retain(|diagnostic| {
        diagnostic.code != codes::QUERY_NEEDS_ENGINE
            || diagnostic
                .node
                .as_ref()
                .is_none_or(|node| !state.resolved_sql.contains_key(node))
    });
    listed.extend(reported.listed);
    budget.sorting(listed.iter().map(|item| {
        item.code.as_str().len()
            + item.node.as_ref().map_or(0, |id| id.as_str().len())
            + item.location.as_ref().map_or(0, |location| {
                location.path.len()
                    + location
                        .document
                        .as_ref()
                        .map_or(0, |doc| doc.as_str().len())
            })
            + item.message.len()
    }))?;
    package.diagnostics = listed.into();
    let mut by_code = KeptMap::default();
    for (key, count) in package.diagnostic_counts_by_code.iter() {
        let count = if key.code() == &codes::QUERY_NEEDS_ENGINE {
            count.saturating_sub(suppressed)
        } else {
            *count
        };
        if count != 0 {
            budget.insert(&mut by_code, key.clone(), count)?;
        }
    }
    for (key, &count) in reported.by_code.iter() {
        if let Some(previous) = by_code.get_mut(key) {
            *previous += count;
        } else {
            budget.insert(&mut by_code, DiagnosticKey::new(key.code().clone()), count)?;
        }
    }
    package.diagnostic_counts_by_code = by_code;
    let counts = &mut package.diagnostic_counts_by_severity;
    counts.error += reported.by_severity.error;
    counts.warning += reported.by_severity.warning;
    counts.info = counts.info.saturating_sub(suppressed) + reported.by_severity.info;
    package.inventory.budget_used = budget.used();
    Ok(differs)
}

fn record_findings(state: &mut Comparison<'_>, oracle: &Oracle) -> Result<(), Spent> {
    let mut omitted_tables = KeptMap::default();
    let mut omitted_queries = KeptMap::default();
    for finding in &oracle.findings {
        state.budget().step(1)?;
        let table = |id: super::TableId| &oracle.tables[id.ordinal() as usize - 1].name;
        let query = |id: super::QueryId| &oracle.queries[id.ordinal() as usize - 1].name;
        use FindingDetail as F;
        let read_failure = match &finding.detail {
            F::NotFinite {
                table: id, field, ..
            }
            | F::FinerThanMillisecond {
                table: id, field, ..
            } => {
                let (code, severity, message) = if matches!(&finding.detail, F::NotFinite { .. }) {
                    (
                        codes::NON_FINITE_VALUE,
                        Severity::Warning,
                        "The field has non-finite values.",
                    )
                } else {
                    (
                        codes::FINER_THAN_MILLISECOND,
                        Severity::Info,
                        "The engine rounded dates to milliseconds.",
                    )
                };
                let node = state.table_child(kind::FIELD, table(*id), field)?;
                state.emit(Some(node), code, severity, message)?;
                None
            }
            F::ReadFailed { object, .. } => Some(match object {
                ReadFailureObject::Description { name, object_kind } => {
                    let kind = match object_kind {
                        ObjectKind::Table => kind::TABLE,
                        ObjectKind::Query => kind::QUERY,
                    };
                    state.node(kind, name)?
                }
                ReadFailureObject::TableRows { table: id } => {
                    state.node(kind::TABLE, table(*id))?
                }
            }),
            F::QueryNotRun { query: id, reason } => {
                let node = state.node(kind::QUERY, query(*id))?;
                state.emit(
                    Some(node),
                    codes::QUERY_NOT_RUN,
                    Severity::Info,
                    query_reason(*reason),
                )?;
                if !omitted_queries.contains_key(id) {
                    state.budget().insert(&mut omitted_queries, *id, None)?;
                }
                None
            }
            _ => None,
        };
        if let Some(node) = read_failure {
            state.emit(
                Some(node),
                codes::ENGINE_READ_FAILED,
                Severity::Warning,
                "The engine could not read the object or its rows.",
            )?;
        }
        let omission = match &finding.detail {
            F::TableTooLarge { table, .. } => {
                Some((ObjectId::Table { table: *table }, "tableTooLarge"))
            }
            F::NoCanonicalForm { table, .. } => {
                Some((ObjectId::Table { table: *table }, "noCanonicalForm"))
            }
            F::ReadFailed {
                object: ReadFailureObject::TableRows { table },
                ..
            } => Some((ObjectId::Table { table: *table }, "readFailed")),
            F::ValueTooLarge { object, .. } => Some((*object, "valueTooLarge")),
            F::RowTooLarge { object, .. } => Some((*object, "rowTooLarge")),
            F::ResultTooLarge { query, .. } => {
                Some((ObjectId::Query { query: *query }, "resultTooLarge"))
            }
            _ => None,
        };
        match omission {
            Some((ObjectId::Table { table }, reason)) => {
                state.budget().insert(&mut omitted_tables, table, reason)?
            }
            Some((ObjectId::Query { query }, reason)) => {
                state
                    .budget()
                    .insert(&mut omitted_queries, query, Some(reason))?
            }
            None => {}
        }
    }
    for table in &oracle.tables {
        state.budget().step(1)?;
        if table.rows.is_none() {
            let node = state.node(kind::TABLE, &table.name)?;
            let reason = omitted_tables
                .get(&table.id)
                .copied()
                .unwrap_or("no finding");
            state.emit(
                Some(node),
                codes::TABLE_ROWS_NOT_EXPORTED,
                Severity::Warning,
                format!("Rows not exported: {reason}."),
            )?;
        }
    }
    for query in &oracle.queries {
        state.budget().step(1)?;
        let (severity, reason) = match omitted_queries.get(&query.id) {
            Some(Some(reason)) => (Severity::Info, *reason),
            None if query.result.is_none() => (Severity::Warning, "no finding"),
            _ => continue,
        };
        let node = state.node(kind::QUERY, &query.name)?;
        state.emit(
            Some(node),
            codes::QUERY_NOT_RUN,
            severity,
            format!("Query result not exported: {reason}."),
        )?;
    }
    let mut parts = oracle.exporter.split('.');
    if let [Some(major), Some(minor), Some(patch)] =
        std::array::from_fn(|_| parts.next().and_then(crate::number::parse_integer))
        && parts.next().is_none()
        && [major, minor, patch] < KNOWN_EXPORTER_VERSION
    {
        state.emit(
            None,
            codes::OLDER_EXPORTER,
            Severity::Info,
            "The exporter predates the reader's known version.",
        )?;
    }
    Ok(())
}

const fn query_reason(reason: QueryNotRunReason) -> &'static str {
    match reason {
        QueryNotRunReason::Parameters => "Query not run: parameters.",
        QueryNotRunReason::Action => "Query not run: action.",
        QueryNotRunReason::DataDefinition => "Query not run: dataDefinition.",
        QueryNotRunReason::PassThrough => "Query not run: passThrough.",
        QueryNotRunReason::Crosstab => "Query not run: crosstab.",
        QueryNotRunReason::ColumnType => "Query not run: columnType.",
        QueryNotRunReason::UnknownKind => "Query not run: unknownKind.",
        QueryNotRunReason::ExternalSource => "Query not run: externalSource.",
        QueryNotRunReason::EngineNotSandboxed => "Query not run: engineNotSandboxed.",
        QueryNotRunReason::Failed { .. } => "Query not run: failed.",
    }
}

#[cfg(test)]
mod tests {
    use super::size_differs;

    #[test]
    fn the_four_measured_storage_and_serialized_sizes_agree() {
        assert!(!size_differs(Some("memo"), 536_870_910, 0, true));
        assert!(!size_differs(Some("hyperlink"), 536_870_910, 0, true));
        assert!(!size_differs(Some("oleobject"), 1_476_395_008, 0, true));
        assert!(!size_differs(Some("replicationid"), 38, 16, true));
        assert!(size_differs(Some("memo"), 536_870_909, 0, true));
        assert!(size_differs(Some("memo"), 536_870_910, 0, false));
    }
}
