use std::collections::{BTreeMap, btree_map::Entry};
use std::fs::File;
use std::io::{BufRead, BufReader, Read as _};
use std::path::Path;

use serde::Serialize;

use super::super::{
    Cell, Error as BundleError, Limits, Oracle, ReadBudget, Row, RowSource, Sha256Digest, TableId,
    rows::hash_row, v1, visit_payload,
};
use super::{Error, child_sql::Child, decode_literal, plan::TablePlan, read::consume};

/// One mismatched key (or hash for a table without a key).
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Difference {
    /// Table containing the difference.
    pub table: TableId,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) field: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    key: Option<Vec<KeyCell>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    hash: Option<Sha256Digest>,
    changed: u64,
    missing: u64,
    extra: u64,
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(untagged)]
enum KeyCell {
    Text(String),
    Utf16 { utf16: Vec<u16> },
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Key {
    Primary(Vec<KeyCell>),
    Hash(Sha256Digest),
}

/// The script's row proof, over the exporter hashes and the parsed SQL rows.
#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Proof {
    /// Equal rows per table, with multiplicity.
    pub rows_proved: BTreeMap<TableId, u64>,
    /// Missing, changed and extra rows, without treating equal rows as a set.
    pub differences: Vec<Difference>,
    #[serde(skip)]
    pub(super) child_rows: BTreeMap<String, u64>,
}

#[derive(Default)]
pub(super) struct Counts {
    pub(super) expected: u64,
    pub(super) actual: u64,
}

#[derive(Clone, Copy)]
pub(super) enum Side {
    Expected,
    Actual,
}

#[cfg(test)]
fn occurrence<K: Copy + Ord>(
    counts: &mut BTreeMap<K, Counts>,
    key: K,
    side: Side,
    budget: &ReadBudget,
) -> Result<(), Error> {
    occurrence_work::<K>(counts.len(), budget)?;
    occurrence_at(counts, key, side, budget, None)
}

pub(super) fn occurrence_work<K>(entries: usize, budget: &ReadBudget) -> Result<(), Error> {
    budget.step(1).map_err(BundleError::from)?;
    budget
        .ordered_probe(entries, size_of::<K>())
        .map_err(BundleError::from)?;
    Ok(())
}

pub(super) fn occurrence_at<K: Copy + Ord>(
    counts: &mut BTreeMap<K, Counts>,
    key: K,
    side: Side,
    budget: &ReadBudget,
    reserved: Option<&ReadBudget>,
) -> Result<(), Error> {
    let counts = match counts.entry(key) {
        Entry::Occupied(entry) => entry.into_mut(),
        Entry::Vacant(entry) => {
            // Charge node slack as well as the retained fixed-size key and counters.
            let bytes = (2 * size_of::<(K, Counts)>() + 64) as u64;
            if let Some(reserved) = reserved {
                reserved.charge(bytes.max(176)).map_err(BundleError::from)?;
            } else {
                budget.charge(bytes).map_err(BundleError::from)?;
            }
            entry.insert(Counts::default())
        }
    };
    let slot = match side {
        Side::Expected => &mut counts.expected,
        Side::Actual => &mut counts.actual,
    };
    *slot = slot.checked_add(1).ok_or(Error::OccurrenceOverflow)?;
    Ok(())
}

type ChildHashes = BTreeMap<(TableId, usize, Sha256Digest), Counts>;

pub(super) fn prove(
    bundle: &Path,
    path: &Path,
    oracle: &Oracle,
    plans: &BTreeMap<TableId, TablePlan<'_>>,
    children: &BTreeMap<String, Child>,
) -> Result<Proof, Error> {
    let active: BTreeMap<_, _> = plans
        .values()
        .filter(|p| p.reasons.is_empty())
        .map(|p| (p.table.name.as_str(), p))
        .collect();
    let mut hashes = BTreeMap::<(TableId, Sha256Digest), Counts>::new();
    let mut child_hashes = ChildHashes::new();
    read_script(
        path,
        &active,
        children,
        |plan, row| {
            // Charging this legacy counter like query occurrences would newly refuse
            // large table bundles.
            hashes
                .entry((plan.table.id, hash_row(row)))
                .or_default()
                .actual += 1;
            Ok(())
        },
        |child, row| {
            child_hashes
                .entry((child.table, child.ordinal, hash_row(row)))
                .or_default()
                .actual += 1;
            Ok(())
        },
    )?;
    read_expected(
        bundle,
        oracle,
        plans,
        children,
        Some(&mut child_hashes),
        |plan, hash, _| hashes.entry((plan.table.id, hash)).or_default().expected += 1,
    )?;
    let mut result = Proof::default();
    let by_field: BTreeMap<_, _> = children
        .values()
        .map(|child| ((child.table, child.ordinal), child))
        .collect();
    for ((table, ordinal, hash), count) in child_hashes {
        let child = by_field[&(table, ordinal)];
        *result.child_rows.entry(child.name.clone()).or_default() +=
            count.expected.min(count.actual);
        if count.expected != count.actual {
            result.differences.push(Difference {
                table,
                field: Some(child.field.clone()),
                key: None,
                hash: Some(hash),
                changed: 0,
                missing: count.expected.saturating_sub(count.actual),
                extra: count.actual.saturating_sub(count.expected),
            });
        }
    }
    for plan in active.values() {
        result.rows_proved.insert(plan.table.id, 0);
    }
    hashes.retain(|(id, _), count| {
        *result.rows_proved.entry(*id).or_default() += count.expected.min(count.actual);
        count.expected != count.actual
    });
    if hashes.is_empty() {
        return Ok(result);
    }

    // Keep key values only for rows left unmatched by hash, not for the entire table.
    let mut changed = BTreeMap::<(TableId, Key), Counts>::new();
    read_expected(bundle, oracle, plans, children, None, |plan, hash, row| {
        if let Some(count) = hashes.get_mut(&(plan.table.id, hash))
            && count.expected > count.actual
        {
            count.expected -= 1;
            changed
                .entry((plan.table.id, key(plan, row, hash)))
                .or_default()
                .expected += 1;
        }
    })?;
    read_script(
        path,
        &active,
        children,
        |plan, row| {
            let hash = hash_row(row);
            if let Some(count) = hashes.get_mut(&(plan.table.id, hash))
                && count.actual > count.expected
            {
                count.actual -= 1;
                changed
                    .entry((plan.table.id, key(plan, row, hash)))
                    .or_default()
                    .actual += 1;
            }
            Ok(())
        },
        |_, _| Ok(()),
    )?;
    result
        .differences
        .extend(changed.into_iter().map(|((table, key), counts)| {
            let (key, hash) = match key {
                Key::Primary(key) => (Some(key), None),
                Key::Hash(hash) => (None, Some(hash)),
            };
            let changed = counts.expected.min(counts.actual);
            Difference {
                table,
                field: None,
                key,
                hash,
                changed,
                missing: counts.expected - changed,
                extra: counts.actual - changed,
            }
        }));
    Ok(result)
}

fn key(plan: &TablePlan<'_>, row: &[Cell], hash: Sha256Digest) -> Key {
    let values: Option<Vec<_>> = plan
        .key
        .iter()
        .map(|&(i, _)| {
            let position = plan.table.fields[..i].iter().filter(|f| f.in_row).count();
            if let Cell::Text(text) = row.get(position)? {
                Some(String::from_utf16(text).map_or_else(
                    |_| KeyCell::Utf16 {
                        utf16: text.clone(),
                    },
                    KeyCell::Text,
                ))
            } else {
                None
            }
        })
        .collect();
    match values {
        Some(values) if !values.is_empty() => Key::Primary(values),
        _ => Key::Hash(hash),
    }
}

fn read_expected(
    bundle: &Path,
    oracle: &Oracle,
    plans: &BTreeMap<TableId, TablePlan<'_>>,
    children: &BTreeMap<String, Child>,
    child_hashes: Option<&mut ChildHashes>,
    mut record: impl FnMut(&TablePlan<'_>, Sha256Digest, &[Cell]),
) -> Result<(), Error> {
    let read = visit_payload(
        bundle,
        &Limits::default(),
        child_hashes.is_some() && !children.is_empty(),
        |source, row, _| {
            if let RowSource::Table { table, hash } = source
                && let Some(plan) = plans.get(&table.id)
                && plan.reasons.is_empty()
            {
                record(plan, hash, row);
            }
        },
    )?;
    if read.oracle != *oracle
        || children.values().any(|child| {
            read.attachment_errors
                .contains_key(&(child.table, child.ordinal))
        })
    {
        return Err(Error::ChangedBundle);
    }
    if let Some(hashes) = child_hashes {
        for child in children.values() {
            let parents = read
                .attachments
                .get(&(child.table, child.ordinal))
                .ok_or(Error::ChangedBundle)?;
            let files = parents.iter().flat_map(|parent| &parent.files);
            let mut occurrences = 0;
            for file in files {
                occurrences += 1;
                hashes
                    .entry((child.table, child.ordinal, file.row_sha256))
                    .or_default()
                    .expected += 1;
            }
            let expected = oracle.tables[child.table.ordinal() as usize - 1].fields[child.ordinal]
                .complex
                .as_ref()
                .and_then(|field| field.entries);
            if expected != Some(occurrences) {
                return Err(Error::ChangedBundle);
            }
        }
    }
    Ok(())
}

pub(super) fn read_script(
    path: &Path,
    active: &BTreeMap<&str, &TablePlan<'_>>,
    children: &BTreeMap<String, Child>,
    mut record: impl FnMut(&TablePlan<'_>, &[Cell]) -> Result<(), Error>,
    mut record_child: impl FnMut(&Child, &[Cell]) -> Result<(), Error>,
) -> Result<(), Error> {
    let mut file = BufReader::new(File::open(path)?);
    let mut raw = String::new();
    let mut line = 0;
    let mut total = 0;
    let cap = active
        .values()
        .filter_map(|p| p.table.rows.as_ref())
        .map(|r| r.count)
        .sum::<u64>()
        + children
            .values()
            .map(|child| child.rows.len() as u64)
            .sum::<u64>()
        + v1::MAX_ROWS;
    loop {
        raw.clear();
        let len = file
            .by_ref()
            .take((5 * v1::MAX_ROW_BYTES) as u64)
            .read_line(&mut raw)?;
        if len == 0 {
            break;
        }
        line += 1;
        let invalid = || Error::Script { line };
        let mut input = raw.strip_suffix('\n').ok_or_else(invalid)?;
        if consume(&mut input, "    INSERT INTO [dbo].") {
            total += 1;
            if total > cap {
                return Err(invalid());
            }
            let name = identifier(&mut input).ok_or_else(invalid)?;
            if let Some(plan) = active.get(name.as_str()) {
                let row = insert(plan, &mut input).ok_or_else(invalid)?;
                record(plan, &row)?;
            } else if let Some(child) = children.get(&name) {
                let row = child.parse(&mut input).ok_or_else(invalid)?;
                record_child(child, &row)?;
            } else {
                return Err(invalid());
            }
        } else if !framing(input, active, children) {
            return Err(invalid());
        }
    }
    Ok(())
}

fn framing(
    mut input: &str,
    active: &BTreeMap<&str, &TablePlan<'_>>,
    children: &BTreeMap<String, Child>,
) -> bool {
    if matches!(
        input,
        "SET NOCOUNT ON;"
            | "SET XACT_ABORT ON;"
            | "BEGIN TRANSACTION;"
            | "BEGIN"
            | "END;"
            | "COMMIT TRANSACTION;"
    ) {
        return true;
    }
    let guard = consume(&mut input, "IF NOT EXISTS (SELECT 1 FROM [dbo].");
    if !guard && !consume(&mut input, "    SET IDENTITY_INSERT [dbo].") {
        return false;
    }
    identifier(&mut input).is_some_and(|name| {
        active.contains_key(name.as_str()) || (guard && children.contains_key(&name))
    }) && if guard {
        input == ")"
    } else {
        matches!(input, " ON;" | " OFF;")
    }
}

pub(super) fn identifier(input: &mut &str) -> Option<String> {
    if !consume(input, "[") {
        return None;
    }
    let mut name = String::new();
    loop {
        let (segment, rest) = input.split_once(']')?;
        name.push_str(segment);
        *input = rest;
        if !consume(input, "]") {
            return Some(name);
        }
        name.push(']');
    }
}

pub(super) fn insert(plan: &TablePlan<'_>, input: &mut &str) -> Option<Row> {
    if !consume(input, " (") {
        return None;
    }
    let stored = || {
        plan.calculations
            .iter()
            .enumerate()
            .filter(|(i, calc)| plan.table.fields[*i].in_row && calc.is_none())
            .map(|(i, _)| i)
    };
    for (n, i) in stored().enumerate() {
        if (n > 0 && !consume(input, ", ")) || identifier(input)? != plan.table.fields[i].name {
            return None;
        }
    }
    if !consume(input, ") VALUES (") {
        return None;
    }
    let mut row = vec![Cell::Null; plan.kinds.len()];
    for (n, i) in stored().enumerate() {
        if n > 0 && !consume(input, ", ") {
            return None;
        }
        row[i] = decode_literal(plan.kinds[i]?, input)?;
    }
    for (i, calc) in plan.calculations.iter().enumerate() {
        if let Some(calc) = calc {
            row[i] = calc.evaluate(&row)?;
        }
    }
    (*input == ");").then(|| {
        row.into_iter()
            .zip(&plan.table.fields)
            .filter_map(|(cell, field)| field.in_row.then_some(cell))
            .collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duplicate_occurrences_are_counted_without_allocating_another_entry() {
        let mut bag = BTreeMap::new();
        let digest = hash_row(&[Cell::Null]);
        let budget = ReadBudget::new(
            (2 * size_of::<((u8, Sha256Digest), Counts)>() + 64) as u64,
            20,
        );
        for side in [Side::Expected, Side::Actual, Side::Expected] {
            assert!(occurrence(&mut bag, (1_u8, digest), side, &budget).is_ok());
        }
        assert_eq!(
            (bag[&(1, digest)].expected, bag[&(1, digest)].actual),
            (2, 1)
        );
        assert!(matches!(
            occurrence(&mut bag, (2, digest), Side::Actual, &budget),
            Err(Error::Bundle(BundleError::Budget(_)))
        ));
        assert_eq!(bag.len(), 1);
    }

    #[test]
    fn repeated_occurrences_respect_work_and_never_wrap() {
        let digest = hash_row(&[Cell::Null]);
        let mut bag = BTreeMap::from([(
            digest,
            Counts {
                expected: u64::MAX,
                actual: 0,
            },
        )]);
        assert!(matches!(
            occurrence(
                &mut bag,
                digest,
                Side::Actual,
                &ReadBudget::new(u64::MAX, 1)
            ),
            Err(Error::Bundle(BundleError::Budget(_)))
        ));
        assert!(matches!(
            occurrence(
                &mut bag,
                digest,
                Side::Expected,
                &ReadBudget::new(u64::MAX, 20)
            ),
            Err(Error::OccurrenceOverflow)
        ));
        assert_eq!((bag[&digest].expected, bag[&digest].actual), (u64::MAX, 0));
    }
}
