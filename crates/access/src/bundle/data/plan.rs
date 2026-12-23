use std::collections::{BTreeMap, BTreeSet};

use rfm_ir::DiagnosticCode;

use super::super::{
    Cell, FindingDetail as F, ObjectId, Oracle, ReadFailureObject, Table, TableId, ValueType,
};
use super::{
    SqlType, ValueError, calculated::Calculation, child_sql::AttachmentRefusal, encode_literal,
};
use crate::codes;

pub(in super::super) struct TablePlan<'a> {
    pub table: &'a Table,
    pub kinds: Vec<Option<SqlType>>,
    pub(super) calculations: Vec<Option<Calculation>>,
    pub key: Vec<(usize, bool)>,
    pub not_null: Vec<bool>,
    pub constraint: String,
    pub reasons: BTreeSet<(DiagnosticCode, Option<usize>)>,
    pub(super) attachment_refusals: BTreeMap<usize, AttachmentRefusal>,
}

pub(super) fn name_key(name: &str) -> String {
    name.trim_end_matches(' ')
        .chars()
        .map(|c| {
            unicode_case_mapping::case_folded(c)
                .and_then(|n| char::from_u32(n.get()))
                .unwrap_or(c)
        })
        .collect()
}

pub(super) fn bad_name(name: &str) -> bool {
    name.trim_end_matches(' ').is_empty()
        || name.encode_utf16().count() > 128
        || name.chars().any(char::is_control)
        || name.contains("$(")
}

pub(in super::super) fn plan(oracle: &Oracle) -> BTreeMap<TableId, TablePlan<'_>> {
    let names = name_counts(
        oracle
            .tables
            .iter()
            .map(|t| t.name.as_str())
            .chain(oracle.links.iter().map(|t| t.name.as_str())),
    );
    let mut plans: BTreeMap<_, _> = oracle
        .tables
        .iter()
        .map(|t| {
            let base = format!("pk_{}", t.id);
            let constraint = if names.contains_key(&base) {
                (1..=names.len())
                    .map(|suffix| format!("{base}_{suffix}"))
                    .find(|name| !names.contains_key(name))
                    .unwrap_or(base)
            } else {
                base
            };
            (t.id, TablePlan::new(t, constraint, &names))
        })
        .collect();
    for finding in &oracle.findings {
        let (table, field, code) = match &finding.detail {
            F::NotFinite { table, field, .. } => (*table, Some(field), codes::SQL_NON_FINITE),
            F::FinerThanMillisecond { table, field, .. } => {
                (*table, Some(field), codes::SQL_SUBMILLISECOND)
            }
            F::NoCanonicalForm { table, field, .. } => {
                (*table, Some(field), codes::SQL_UNMAPPED_FIELD)
            }
            F::TableTooLarge { table, .. }
            | F::ValueTooLarge {
                object: ObjectId::Table { table },
                ..
            }
            | F::RowTooLarge {
                object: ObjectId::Table { table },
                ..
            }
            | F::ReadFailed {
                object: ReadFailureObject::TableRows { table },
                ..
            } => (*table, None, codes::SQL_NO_ROWS),
            F::ValueTooLarge {
                object: ObjectId::Query { .. },
                ..
            }
            | F::RowTooLarge {
                object: ObjectId::Query { .. },
                ..
            }
            | F::ResultTooLarge { .. }
            | F::ComplexField { .. }
            | F::StartsWith { .. }
            | F::UnknownType { .. }
            | F::UnknownQueryKind { .. }
            | F::Link { .. }
            | F::QueryNotRun { .. }
            | F::ReadFailed {
                object: ReadFailureObject::Description { .. },
                ..
            }
            | F::SourceRedacted { .. }
            | F::HiddenNotRead
            | F::SystemObjectsSkipped { .. }
            | F::OpenedAtStart { .. }
            | F::StartupRemoved { .. }
            | F::PackageCleaned { .. } => continue,
        };
        if let Some(plan) = plans.get_mut(&table) {
            let position = if let F::ValueTooLarge { column, .. } = finding.detail {
                Some(column.get() as usize - 1)
            } else {
                field.and_then(|name| plan.table.fields.iter().position(|f| f.name == *name))
            };
            plan.reasons.insert((code, position));
        }
    }
    for plan in plans.values_mut() {
        if plan.table.rows.is_none() && plan.reasons.is_empty() {
            plan.reasons.insert((codes::SQL_NO_ROWS, None));
        }
    }
    plans
}

fn name_counts<'a>(names: impl Iterator<Item = &'a str>) -> BTreeMap<String, usize> {
    let mut counts = BTreeMap::new();
    for name in names {
        *counts.entry(name_key(name)).or_default() += 1;
    }
    counts
}

impl<'a> TablePlan<'a> {
    fn new(table: &'a Table, constraint: String, names: &BTreeMap<String, usize>) -> Self {
        let mut reasons = BTreeSet::new();
        if table.name.starts_with('#')
            || bad_name(&table.name)
            || names
                .get(&name_key(&table.name))
                .copied()
                .unwrap_or_default()
                > 1
        {
            reasons.insert((codes::SQL_NAME, None));
        }
        let fields = name_counts(table.fields.iter().map(|f| f.name.as_str()));
        let mut kinds = Vec::new();
        let mut calculations = Vec::new();
        let mut identity_seen = false;
        for (i, field) in table.fields.iter().enumerate() {
            let kind = SqlType::for_field(field);
            if bad_name(&field.name)
                || fields
                    .get(&name_key(&field.name))
                    .copied()
                    .unwrap_or_default()
                    > 1
            {
                reasons.insert((codes::SQL_NAME, Some(i)));
            }
            let calculation = Calculation::plan(table, i);
            if field.expression.is_some() && calculation.is_none() {
                reasons.insert((codes::SQL_CALCULATED_FIELD, Some(i)));
            }
            if let Some(complex) = &field.complex {
                if complex.attachment.is_none() {
                    reasons.insert((codes::SQL_COMPLEX_FIELD, Some(i)));
                }
            } else if kind.is_none() || (table.rows.is_some() && !field.in_row) {
                reasons.insert((codes::SQL_UNMAPPED_FIELD, Some(i)));
            }
            if kind == Some(SqlType::Identity) && std::mem::replace(&mut identity_seen, true) {
                reasons.insert((codes::SQL_UNMAPPED_FIELD, Some(i)));
            }
            kinds.push(kind);
            calculations.push(calculation);
        }
        if !table.fields.iter().any(|f| f.in_row) {
            reasons.insert((codes::SQL_UNMAPPED_FIELD, None));
        } else if calculations.iter().all(Option::is_some) {
            reasons.extend((0..kinds.len()).map(|i| (codes::SQL_CALCULATED_FIELD, Some(i))));
        }
        let mut key = Vec::new();
        let mut key_bytes = 0;
        let mut primary = table.indexes.iter().filter(|index| index.primary);
        if let Some(index) = primary.next() {
            if index.fields.is_empty() || primary.next().is_some() {
                reasons.insert((codes::SQL_PRIMARY_KEY, None));
            }
            for field in &index.fields {
                if let Some(i) = table.fields.iter().position(|f| f.name == field.name) {
                    if key.iter().any(|&(j, _)| i == j) {
                        reasons.insert((codes::SQL_PRIMARY_KEY, Some(i)));
                    }
                    key.push((i, field.descending));
                    if let Some(kind) = kinds[i] {
                        if let Some(bytes) = kind.key_bytes() {
                            key_bytes += bytes;
                        } else {
                            reasons.insert((codes::SQL_PRIMARY_KEY, Some(i)));
                        }
                    }
                }
            }
            if key_bytes > 900 {
                reasons.insert((codes::SQL_PRIMARY_KEY, None));
            }
        }
        let not_null = table
            .fields
            .iter()
            .enumerate()
            .map(|(i, field)| {
                field.required
                    || field.auto_number
                    || field.value_type == Some(ValueType::YesNo)
                    || key.iter().any(|&(j, _)| i == j)
            })
            .collect();
        Self {
            table,
            kinds,
            calculations,
            key,
            not_null,
            constraint,
            reasons,
            attachment_refusals: BTreeMap::new(),
        }
    }

    pub fn literals(&mut self, row: &[Cell]) -> Option<Vec<String>> {
        let mut literals = Vec::new();
        let expanded;
        let source = if row.len() == self.table.fields.len()
            || self.calculations.iter().all(Option::is_none)
        {
            row
        } else {
            let mut cells = row.iter().cloned();
            expanded = self
                .table
                .fields
                .iter()
                .map(|f| {
                    if f.in_row {
                        cells.next().unwrap_or(Cell::Null)
                    } else {
                        Cell::Null
                    }
                })
                .collect::<Vec<_>>();
            &expanded
        };
        for ((i, _), cell) in self
            .table
            .fields
            .iter()
            .enumerate()
            .filter(|(_, f)| f.in_row)
            .zip(row)
        {
            if let Some(calculation) = &self.calculations[i] {
                if calculation.evaluate(source).as_ref() != Some(cell) {
                    self.reasons.insert((codes::SQL_CALCULATED_FIELD, Some(i)));
                }
                continue;
            }
            if *cell == Cell::Null && self.not_null[i] {
                self.reasons.insert((codes::SQL_COLUMN_VALUE, Some(i)));
            }
            let Some(kind) = self.kinds[i] else { continue };
            match encode_literal(kind, cell) {
                Ok(literal) => literals.push(literal),
                Err(ValueError::NonFinite) => {
                    self.reasons.insert((codes::SQL_NON_FINITE, Some(i)));
                }
                Err(ValueError::OutsideColumn) => {
                    self.reasons.insert((codes::SQL_COLUMN_VALUE, Some(i)));
                }
            }
        }
        self.reasons.is_empty().then_some(literals)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "the synthetic fixture must be valid")]
mod tests {
    use super::*;

    #[test]
    fn data_plan_refuses_local_link_name_collision() {
        let source = rfm_testkit::access::bundle("synthetic2");
        let mut oracle = super::super::super::inspect(source.dir())
            .unwrap()
            .bundle
            .oracle;
        let id = oracle.tables[1].id;
        assert!(plan(&oracle)[&id].reasons.is_empty());
        oracle.links[0].name = oracle.tables[1].name.to_uppercase();
        assert!(
            plan(&oracle)[&id]
                .reasons
                .contains(&(codes::SQL_NAME, None))
        );
    }

    #[test]
    fn data_plan_refuses_invalid_primary_keys_and_no_columns() {
        let source = rfm_testkit::access::bundle("synthetic1");
        let oracle = super::super::super::inspect(source.dir())
            .unwrap()
            .bundle
            .oracle;
        let original = &oracle.tables[0];
        let id = original.id;
        assert!(plan(&oracle)[&id].reasons.is_empty());
        let pk = original.indexes.iter().position(|i| i.primary).unwrap();
        let first = original.indexes[pk].fields[0].clone();
        let position = original
            .fields
            .iter()
            .position(|f| f.name == first.name)
            .unwrap();
        let mut empty = oracle.clone();
        empty.tables[0].indexes[pk].fields.clear();
        assert!(
            plan(&empty)[&id]
                .reasons
                .contains(&(codes::SQL_PRIMARY_KEY, None)),
            "empty PK"
        );
        let mut second = oracle.clone();
        second.tables[0].indexes.push(original.indexes[pk].clone());
        assert!(
            plan(&second)[&id]
                .reasons
                .contains(&(codes::SQL_PRIMARY_KEY, None)),
            "second PK"
        );
        let mut repeated = oracle.clone();
        repeated.tables[0].indexes[pk].fields.push(first);
        assert!(
            plan(&repeated)[&id]
                .reasons
                .contains(&(codes::SQL_PRIMARY_KEY, Some(position))),
            "repeated column"
        );
        let mut no_fields = oracle;
        no_fields.tables[0].fields.clear();
        assert!(
            plan(&no_fields)[&id]
                .reasons
                .contains(&(codes::SQL_UNMAPPED_FIELD, None)),
            "columnless table"
        );
    }
}
