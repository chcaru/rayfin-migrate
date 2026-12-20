use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::io;

use rfm_bounded::budget::Budget;

use super::finding::Subject;
use super::{
    Error, FindingDetail, ObjectId, ObjectKind, Oracle, Query, QueryKind, ReadFailureObject, json,
    v1,
};
use crate::statement::fixed_crosstab_headings;

const REFERENCE_BYTES: u64 = 96;
pub(super) const MAX_MEMORY: u64 =
    2 * v1::MAX_ORACLE_BYTES + (REFERENCE_BYTES + 32) * json::MAX_ELEMENTS;

struct MatchBytes<'a>(&'a [u8]);

impl io::Write for MatchBytes<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0 = self
            .0
            .strip_prefix(bytes)
            .ok_or(io::ErrorKind::InvalidData)?;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub(super) fn check(oracle: &Oracle, bytes: &[u8], budget: &Budget) -> Result<(), Error> {
    let bytes = bytes.strip_suffix(b"\n").ok_or(Error::NonCanonicalOracle)?;
    budget.charge(2 * bytes.len() as u64)?;
    budget.work(4 * bytes.len())?;
    let mut output = MatchBytes(bytes);
    serde_json::to_writer_pretty(&mut output, oracle).map_err(|_| Error::NonCanonicalOracle)?;
    if !output.0.is_empty() {
        return Err(Error::NonCanonicalOracle);
    }
    check_order(oracle, budget)?;
    check_references(oracle, budget)?;
    for query in &oracle.queries {
        if query.result.is_some() && !can_have_result(query, budget)? {
            return Err(Error::InvalidOracle);
        }
    }
    Ok(())
}

fn check_order(oracle: &Oracle, budget: &Budget) -> Result<(), Error> {
    ordered(oracle.tables.iter().map(|table| table.name.as_str()))?;
    ordered(oracle.links.iter().map(|link| link.name.as_str()))?;
    ordered(oracle.queries.iter().map(|query| query.name.as_str()))?;
    ordered(oracle.relationships.iter().map(|rel| rel.name.as_str()))?;
    for names in [
        &oracle.forms,
        &oracle.reports,
        &oracle.macros,
        &oracle.modules,
    ] {
        ordered(names.iter().map(String::as_str))?;
    }
    for table in &oracle.tables {
        ordered(table.indexes.iter().map(|index| index.name.as_str()))?;
    }
    for pair in oracle.findings.windows(2) {
        let left = pair[0].detail.order_key();
        let right = pair[1].detail.order_key();
        if left.0 > right.0 {
            return Err(Error::NonCanonicalOracle);
        }
        if left.0 == right.0 {
            budget.charge(32)?;
            if subject_name(left.1)
                .encode_utf16()
                .gt(subject_name(right.1).encode_utf16())
            {
                return Err(Error::NonCanonicalOracle);
            }
        }
    }
    Ok(())
}

fn ordered<'a>(names: impl Iterator<Item = &'a str>) -> Result<(), Error> {
    let mut previous: Option<&str> = None;
    for name in names {
        if previous.is_some_and(|last| last.encode_utf16().ge(name.encode_utf16())) {
            return Err(Error::NonCanonicalOracle);
        }
        previous = Some(name);
    }
    Ok(())
}

fn subject_name(subject: Subject<'_>) -> Cow<'_, str> {
    match subject {
        Subject::NoObject => Cow::Borrowed(""),
        Subject::Name(name) => Cow::Borrowed(name),
        Subject::Object(ObjectId::Table { table }) => Cow::Owned(table.to_string()),
        Subject::Object(ObjectId::Query { query }) => Cow::Owned(query.to_string()),
    }
}

type TableReferences<'a> = BTreeMap<&'a str, Option<BTreeSet<&'a str>>>;

fn check_references(oracle: &Oracle, budget: &Budget) -> Result<(), Error> {
    let mut tables = BTreeMap::new();
    for table in &oracle.tables {
        let mut fields = BTreeSet::new();
        for field in &table.fields {
            budget.charge(REFERENCE_BYTES)?;
            budget.ordered_probe(fields.len(), field.name.len())?;
            if !fields.insert(field.name.as_str()) {
                return Err(Error::InvalidReference);
            }
        }
        for field in table.indexes.iter().flat_map(|index| &index.fields) {
            check_field(Some(&fields), &field.name, budget)?;
        }
        insert_table(&mut tables, &table.name, Some(fields), budget)?;
    }
    for link in &oracle.links {
        insert_table(&mut tables, &link.name, None, budget)?;
    }
    for finding in &oracle.findings {
        if let FindingDetail::ReadFailed {
            object:
                ReadFailureObject::Description {
                    name,
                    object_kind: ObjectKind::Table,
                },
            ..
        } = &finding.detail
        {
            insert_table(&mut tables, name, None, budget)?;
        }
        check_finding(oracle, &tables, &finding.detail, budget)?;
    }
    for rel in &oracle.relationships {
        let table = referenced_fields(&tables, &rel.table, budget)?;
        let foreign = referenced_fields(&tables, &rel.foreign_table, budget)?;
        for field in &rel.fields {
            check_field(table, &field.name, budget)?;
            check_field(foreign, &field.foreign_name, budget)?;
        }
    }
    Ok(())
}

fn insert_table<'a>(
    tables: &mut TableReferences<'a>,
    name: &'a str,
    fields: Option<BTreeSet<&'a str>>,
    budget: &Budget,
) -> Result<(), Error> {
    budget.charge(REFERENCE_BYTES)?;
    budget.ordered_probe(tables.len(), name.len())?;
    if tables.insert(name, fields).is_some() {
        return Err(Error::InvalidReference);
    }
    Ok(())
}

fn referenced_fields<'a, 'b>(
    tables: &'a TableReferences<'b>,
    name: &str,
    budget: &Budget,
) -> Result<Option<&'a BTreeSet<&'b str>>, Error> {
    budget.ordered_probe(tables.len(), name.len())?;
    tables
        .get(name)
        .map(Option::as_ref)
        .ok_or(Error::InvalidReference)
}

fn check_field(fields: Option<&BTreeSet<&str>>, name: &str, budget: &Budget) -> Result<(), Error> {
    if let Some(fields) = fields {
        budget.ordered_probe(fields.len(), name.len())?;
        if !fields.contains(name) {
            return Err(Error::InvalidReference);
        }
    }
    Ok(())
}

fn check_finding(
    oracle: &Oracle,
    tables: &TableReferences<'_>,
    detail: &FindingDetail,
    budget: &Budget,
) -> Result<(), Error> {
    match (detail.order_key().1, detail) {
        (Subject::Object(ObjectId::Table { table }), _) => {
            let table = oracle
                .tables
                .get(table.ordinal() as usize - 1)
                .filter(|item| item.id == table)
                .ok_or(Error::InvalidReference)?;
            if matches!(detail, FindingDetail::ValueTooLarge { column, .. }
                if column.get() as usize > table.fields.len())
            {
                return Err(Error::InvalidReference);
            }
            if let FindingDetail::NotFinite { field, .. }
            | FindingDetail::FinerThanMillisecond { field, .. }
            | FindingDetail::NoCanonicalForm { field, .. }
            | FindingDetail::ComplexField { field, .. }
            | FindingDetail::UnknownType { field, .. } = detail
            {
                check_field(
                    referenced_fields(tables, &table.name, budget)?,
                    field,
                    budget,
                )?;
            }
        }
        (Subject::Object(ObjectId::Query { query }), _) => {
            let query = oracle
                .queries
                .get(query.ordinal() as usize - 1)
                .filter(|item| item.id == query)
                .ok_or(Error::InvalidReference)?;
            if query.result.is_some()
                && matches!(
                    detail,
                    FindingDetail::QueryNotRun { .. }
                        | FindingDetail::ResultTooLarge { .. }
                        | FindingDetail::ValueTooLarge { .. }
                        | FindingDetail::RowTooLarge { .. }
                        | FindingDetail::UnknownQueryKind { .. }
                        | FindingDetail::SourceRedacted { .. }
                )
            {
                return Err(Error::InvalidOracle);
            }
        }
        (Subject::Name(name), FindingDetail::Link { link_kind, .. }) => {
            budget.ordered_probe(oracle.links.len(), name.len())?;
            let index = oracle
                .links
                .binary_search_by(|link| link.name.encode_utf16().cmp(name.encode_utf16()))
                .map_err(|_| Error::InvalidReference)?;
            if oracle.links[index].kind != *link_kind {
                return Err(Error::InvalidReference);
            }
        }
        _ => {}
    }
    Ok(())
}

fn can_have_result(query: &Query, budget: &Budget) -> Result<bool, Error> {
    if !query.parameters.as_ref().is_some_and(Vec::is_empty) || query.connection.is_some() {
        return Ok(false);
    }
    match (query.kind, query.type_code) {
        (Some(QueryKind::Select), 0) | (Some(QueryKind::Union), 128) => Ok(true),
        (Some(QueryKind::Crosstab), 16) => Ok(fixed_crosstab_headings(budget, &query.sql)?),
        _ => Ok(false),
    }
}
