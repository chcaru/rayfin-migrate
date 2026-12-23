use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufRead, BufReader, Read as _};
use std::path::Path;

use serde::Serialize;

use super::super::{
    Cell, Limits, Oracle, Row, RowSource, Sha256Digest, TableId, rows::hash_row, v1, visit_rows,
};
use super::{Error, decode_literal, plan::TablePlan, read::consume};

/// One mismatched key (or hash for a table without a key).
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Difference {
    /// Table containing the difference.
    pub table: TableId,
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
}

#[derive(Default)]
struct Counts {
    expected: u64,
    actual: u64,
}

pub(super) fn prove(
    bundle: &Path,
    path: &Path,
    oracle: &Oracle,
    plans: &BTreeMap<TableId, TablePlan<'_>>,
) -> Result<Proof, Error> {
    let active: BTreeMap<_, _> = plans
        .values()
        .filter(|p| p.reasons.is_empty())
        .map(|p| (p.table.name.as_str(), p))
        .collect();
    let mut hashes = BTreeMap::<(TableId, Sha256Digest), Counts>::new();
    read_script(path, &active, |plan, row| {
        hashes
            .entry((plan.table.id, hash_row(row)))
            .or_default()
            .actual += 1;
    })?;
    read_expected(bundle, oracle, plans, |plan, hash, _| {
        hashes.entry((plan.table.id, hash)).or_default().expected += 1;
    })?;
    let mut result = Proof::default();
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
    read_expected(bundle, oracle, plans, |plan, hash, row| {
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
    read_script(path, &active, |plan, row| {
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
    })?;
    result.differences = changed
        .into_iter()
        .map(|((table, key), counts)| {
            let (key, hash) = match key {
                Key::Primary(key) => (Some(key), None),
                Key::Hash(hash) => (None, Some(hash)),
            };
            let changed = counts.expected.min(counts.actual);
            Difference {
                table,
                key,
                hash,
                changed,
                missing: counts.expected - changed,
                extra: counts.actual - changed,
            }
        })
        .collect();
    Ok(result)
}

fn key(plan: &TablePlan<'_>, row: &[Cell], hash: Sha256Digest) -> Key {
    let values: Option<Vec<_>> = plan
        .key
        .iter()
        .map(|&(i, _)| {
            if let Cell::Text(text) = row.get(i)? {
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
    mut record: impl FnMut(&TablePlan<'_>, Sha256Digest, &[Cell]),
) -> Result<(), Error> {
    let read = visit_rows(bundle, &Limits::default(), |source, row| {
        if let RowSource::Table { table, hash } = source
            && let Some(plan) = plans.get(&table.id)
            && plan.reasons.is_empty()
        {
            record(plan, hash, row);
        }
    })?;
    if read.oracle != *oracle {
        return Err(Error::ChangedBundle);
    }
    Ok(())
}

fn read_script(
    path: &Path,
    active: &BTreeMap<&str, &TablePlan<'_>>,
    mut record: impl FnMut(&TablePlan<'_>, &[Cell]),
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
            let plan = active.get(name.as_str()).ok_or_else(invalid)?;
            let row = insert(plan, &mut input).ok_or_else(invalid)?;
            record(plan, &row);
        } else if !framing(input, active) {
            return Err(invalid());
        }
    }
    Ok(())
}

fn framing(mut input: &str, active: &BTreeMap<&str, &TablePlan<'_>>) -> bool {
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
    identifier(&mut input).is_some_and(|name| active.contains_key(name.as_str()))
        && if guard {
            input == ")"
        } else {
            matches!(input, " ON;" | " OFF;")
        }
}

fn identifier(input: &mut &str) -> Option<String> {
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

fn insert(plan: &TablePlan<'_>, input: &mut &str) -> Option<Row> {
    if !consume(input, " (") {
        return None;
    }
    let stored = || {
        plan.calculations
            .iter()
            .enumerate()
            .filter(|(_, calc)| calc.is_none())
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
    (*input == ");").then_some(row)
}
