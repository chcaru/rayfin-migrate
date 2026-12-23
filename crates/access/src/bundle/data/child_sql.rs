use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Write};

use serde::Serialize;

use super::super::{Bundle, Cell, Oracle, ReadBudget, Row, TableId, attachment::Parents, v1};
use super::plan::{TablePlan, bad_name, name_key};
use super::proof::identifier as read_identifier;
use super::read::consume;
use super::sql::{hash_term, identifier};
use super::{SqlType, codes, decode_literal, encode_literal};

const COLUMNS: [(&str, SqlType); 7] = [
    ("occurrence", SqlType::Int),
    ("file_name", SqlType::LongText),
    ("file_type", SqlType::LongText),
    ("file_flags", SqlType::Int),
    ("file_timestamp", SqlType::Date),
    ("file_url", SqlType::LongText),
    ("file_bytes", SqlType::Ole),
];
const MAX_PARENT_KEY_BYTES: u32 = 900 - 4;
const MAX_LITERAL_ROW_BYTES: usize = 5 * v1::MAX_ROW_BYTES - 4096;

#[derive(Clone, Debug, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub(super) enum AttachmentRefusal {
    DamagedPart { detail: String },
    CountOnlyBundle,
    Converter { cause: ConverterCause },
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum ConverterCause {
    InvalidChildName,
    ChildNameCollision,
    UnsupportedParentKey,
    ParentKeyTooWide,
    InvalidParentKeys,
    ParentCountDisagrees,
    UnlinkedParent,
    RepeatedParent,
    InvalidLiteral,
    LiteralRowTooLarge,
}

#[derive(Default)]
pub(super) struct ParentKeys {
    keys: BTreeSet<Vec<Vec<u16>>>,
    sql: BTreeSet<Vec<Vec<u16>>>,
    invalid: bool,
}

impl ParentKeys {
    pub(super) fn record(
        &mut self,
        plan: &TablePlan<'_>,
        row: &[Cell],
        budget: &ReadBudget,
    ) -> Result<(), super::super::Error> {
        let keys = plan
            .key
            .iter()
            .map(|&(i, _)| {
                let position = plan.table.fields[..i].iter().filter(|f| f.in_row).count();
                let Cell::Text(text) = row.get(position)? else {
                    return None;
                };
                plan.table.fields[i].in_row.then_some(text)
            })
            .collect::<Option<Vec<_>>>();
        let Some(keys) = keys else {
            self.invalid = true;
            return Ok(());
        };
        // Both keys are indexed. Include vector/node overhead and the Unicode folding scratch.
        let units: usize = keys.iter().map(|text| text.len()).sum();
        budget.charge((256 + 3 * size_of::<Vec<u16>>() * keys.len() + 16 * units) as u64)?;
        let sql = keys
            .iter()
            .zip(&plan.key)
            .map(|(key, &(i, _))| {
                if matches!(plan.kinds[i], Some(SqlType::ShortText(_))) {
                    let text = String::from_utf16(key).ok()?;
                    Some(name_key(&text).encode_utf16().collect())
                } else {
                    Some((*key).clone())
                }
            })
            .collect::<Option<Vec<_>>>();
        self.invalid |= !self.keys.insert(keys.into_iter().cloned().collect())
            || !sql.is_some_and(|sql| self.sql.insert(sql));
        Ok(())
    }
}

pub(super) struct Child {
    pub(super) table: TableId,
    pub(super) ordinal: usize,
    pub(super) field: String,
    pub(super) name: String,
    pub(super) id: String,
    pub(super) rows: Vec<Row>,
    keys: Vec<(String, SqlType, bool)>,
}

fn name(parent: &str, field: &str) -> String {
    format!("{parent}__{field}__attachments")
}

pub(super) fn prepare(
    oracle: &Oracle,
    bundle: &mut Bundle,
    plans: &mut BTreeMap<TableId, TablePlan<'_>>,
    keys: &BTreeMap<TableId, ParentKeys>,
) -> BTreeMap<String, Child> {
    let mut names = BTreeMap::<String, usize>::new();
    for existing in oracle
        .tables
        .iter()
        .map(|t| t.name.as_str())
        .chain(oracle.links.iter().map(|t| t.name.as_str()))
        .chain(plans.values().map(|p| p.constraint.as_str()))
    {
        *names.entry(name_key(existing)).or_default() += 1;
    }
    for table in &oracle.tables {
        for field in &table.fields {
            if field.type_code == 101 {
                *names
                    .entry(name_key(&name(&table.name, &field.name)))
                    .or_default() += 1;
            }
        }
    }
    let mut children = BTreeMap::new();
    for plan in plans.values_mut() {
        for (i, field) in plan
            .table
            .fields
            .iter()
            .enumerate()
            .filter(|(_, field)| field.type_code == 101)
        {
            if let Some(error) = bundle.attachment_errors.get(&(plan.table.id, i)) {
                plan.reasons.insert((codes::SQL_COMPLEX_FIELD, Some(i)));
                plan.attachment_refusals.insert(
                    i,
                    AttachmentRefusal::DamagedPart {
                        detail: error.to_string(),
                    },
                );
            } else if field
                .complex
                .as_ref()
                .is_some_and(|complex| complex.attachment.is_none())
                && oracle.version == 1
            {
                plan.attachment_refusals
                    .insert(i, AttachmentRefusal::CountOnlyBundle);
            }
        }
        if plan
            .reasons
            .iter()
            .any(|(code, _)| *code != codes::SQL_COMPLEX_FIELD && *code != codes::SQL_PRIMARY_KEY)
        {
            continue;
        }
        let mut group = Vec::new();
        for (i, field) in plan.table.fields.iter().enumerate() {
            if field.type_code != 101 {
                continue;
            }
            let child_name = name(&plan.table.name, &field.name);
            if let Some(parents) = bundle.attachments.remove(&(plan.table.id, i)) {
                let result = if bad_name(&child_name) || child_name.starts_with('#') {
                    Err(ConverterCause::InvalidChildName)
                } else if names.get(&name_key(&child_name)) != Some(&1) {
                    Err(ConverterCause::ChildNameCollision)
                } else {
                    build(plan, i, child_name, parents, keys.get(&plan.table.id))
                };
                match result {
                    Ok(child) => group.push(child),
                    Err(cause) => {
                        plan.reasons.insert((codes::SQL_COMPLEX_FIELD, Some(i)));
                        plan.attachment_refusals
                            .insert(i, AttachmentRefusal::Converter { cause });
                    }
                }
            }
        }
        if plan.reasons.is_empty() {
            children.extend(group.into_iter().map(|child| (child.name.clone(), child)));
        }
    }
    children
}

fn build(
    plan: &TablePlan<'_>,
    i: usize,
    name: String,
    mut parents: Parents,
    expected: Option<&ParentKeys>,
) -> Result<Child, ConverterCause> {
    let keys = plan
        .key
        .iter()
        .map(|&(col, desc)| {
            let kind = plan.kinds[col]?;
            if !plan.table.fields[col].in_row || plan.calculations[col].is_some() {
                return None;
            }
            Some((
                plan.table.fields[col].name.clone(),
                if kind == SqlType::Identity {
                    SqlType::Int
                } else {
                    kind
                },
                desc,
            ))
        })
        .collect::<Option<Vec<_>>>()
        .ok_or(ConverterCause::UnsupportedParentKey)?;
    let key_bytes = keys
        .iter()
        .map(|(_, kind, _)| kind.key_bytes())
        .sum::<Option<u32>>()
        .ok_or(ConverterCause::UnsupportedParentKey)?;
    if key_bytes > MAX_PARENT_KEY_BYTES {
        return Err(ConverterCause::ParentKeyTooWide);
    }
    if keys.is_empty()
        || plan
            .reasons
            .iter()
            .any(|(code, _)| *code == codes::SQL_PRIMARY_KEY)
    {
        return Err(ConverterCause::UnsupportedParentKey);
    }
    if expected.is_some_and(|p| p.invalid) {
        return Err(ConverterCause::InvalidParentKeys);
    }
    if parents.len() != expected.map_or(0, |p| p.keys.len()) {
        return Err(ConverterCause::ParentCountDisagrees);
    }
    // Detect repeat parents without allocating another copy of the key index.
    parents.sort_unstable_by(|a, b| a.key.cmp(&b.key));
    if parents.windows(2).any(|p| p[0].key == p[1].key) {
        return Err(ConverterCause::RepeatedParent);
    }
    let mut rows = Vec::new();
    for mut parent in parents {
        let key = parent
            .key
            .into_iter()
            .map(|s| s.encode_utf16().collect())
            .collect::<Vec<Vec<u16>>>();
        if !expected.is_some_and(|p| p.keys.contains(&key)) {
            return Err(ConverterCause::UnlinkedParent);
        }
        let key = key.into_iter().map(Cell::Text).collect::<Row>();
        parent.files.sort_unstable();
        for (n, file) in parent.files.into_iter().enumerate() {
            let mut cells = key.clone();
            cells.push(text(Some((n + 1).to_string())));
            let m = file.metadata;
            cells.extend(
                [m.name, m.kind, m.flags, m.timestamp, m.url]
                    .into_iter()
                    .map(text),
            );
            cells.push(Cell::Binary(file.bytes));
            rows.push(cells);
        }
    }
    let child = Child {
        table: plan.table.id,
        field: plan.table.fields[i].name.clone(),
        ordinal: i,
        id: format!("{}-a{}", plan.table.id, i + 1),
        name,
        keys,
        rows,
    };
    for row in &child.rows {
        check_literals(child.columns().map(|(_, kind)| kind).zip(row))?;
    }
    Ok(child)
}

fn check_literals<'a>(
    cells: impl IntoIterator<Item = (SqlType, &'a Cell)>,
) -> Result<(), ConverterCause> {
    let mut bytes = 0;
    for (kind, cell) in cells {
        let lit = encode_literal(kind, cell).map_err(|_| ConverterCause::InvalidLiteral)?;
        // The literal round trip rejects malformed flags and timestamps before writing SQL.
        if decode_literal(kind, &mut lit.as_str()).as_ref() != Some(cell) {
            return Err(ConverterCause::InvalidLiteral);
        }
        bytes += lit.len();
    }
    if bytes > MAX_LITERAL_ROW_BYTES {
        return Err(ConverterCause::LiteralRowTooLarge);
    }
    Ok(())
}

fn text(value: Option<String>) -> Cell {
    value.map_or(Cell::Null, |v| Cell::Text(v.encode_utf16().collect()))
}

impl Child {
    fn columns(&self) -> impl Iterator<Item = (String, SqlType)> + '_ {
        self.keys
            .iter()
            .enumerate()
            .map(|(i, (_, kind, _))| (format!("parent_key_{}", i + 1), *kind))
            .chain(
                COLUMNS
                    .into_iter()
                    .map(|(name, kind)| (name.to_owned(), kind)),
            )
    }

    pub(super) fn definition(&self, out: &mut impl Write, parent: &str) -> io::Result<()> {
        writeln!(out, "CREATE TABLE [dbo].{} (", identifier(&self.name))?;
        for (i, (name, kind)) in self.columns().enumerate() {
            let required = i <= self.keys.len() || name == "file_bytes";
            writeln!(
                out,
                "    {} {kind} {},",
                identifier(&name),
                if required { "NOT NULL" } else { "NULL" }
            )?;
        }
        let local = self
            .columns()
            .take(self.keys.len())
            .map(|(name, _)| identifier(&name))
            .collect::<Vec<_>>();
        let primary = local
            .iter()
            .zip(&self.keys)
            .map(|(name, (_, _, desc))| format!("{name} {}", if *desc { "DESC" } else { "ASC" }))
            .collect::<Vec<_>>()
            .join(", ");
        let remote = self
            .keys
            .iter()
            .map(|(name, _, _)| identifier(name))
            .collect::<Vec<_>>()
            .join(", ");
        writeln!(out, "    PRIMARY KEY ({primary}, [occurrence] ASC),")?;
        writeln!(
            out,
            "    FOREIGN KEY ({}) REFERENCES [dbo].{} ({remote})",
            local.join(", "),
            identifier(parent)
        )?;
        writeln!(out, ");")
    }

    pub(super) fn view(&self, out: &mut impl Write) -> io::Result<()> {
        writeln!(out, "CREATE VIEW [rfm_check].{} AS", identifier(&self.id))?;
        writeln!(
            out,
            "SELECT ROW_NUMBER() OVER (ORDER BY [h]) AS [n], [h] FROM ("
        )?;
        write!(
            out,
            "    SELECT LOWER(CONVERT(char(64), HASHBYTES('SHA2_256', CONVERT(varbinary(max), 0x)"
        )?;
        for (name, kind) in self.columns() {
            write!(out, "\n        + {}", hash_term(kind, &name))?;
        }
        writeln!(
            out,
            "), 2)) AS [h] FROM [dbo].{}\n) AS [x];",
            identifier(&self.name)
        )
    }

    pub(super) fn load(&self, out: &mut impl Write) -> io::Result<()> {
        if self.rows.is_empty() {
            return Ok(());
        }
        let name = identifier(&self.name);
        writeln!(out, "IF NOT EXISTS (SELECT 1 FROM [dbo].{name})\nBEGIN")?;
        let columns = self
            .columns()
            .map(|(name, _)| identifier(&name))
            .collect::<Vec<_>>()
            .join(", ");
        for row in &self.rows {
            write!(out, "    INSERT INTO [dbo].{name} ({columns}) VALUES (")?;
            for (i, ((_, kind), cell)) in self.columns().zip(row).enumerate() {
                if i != 0 {
                    write!(out, ", ")?;
                }
                let literal = encode_literal(kind, cell).map_err(|_| io::ErrorKind::InvalidData)?;
                write!(out, "{literal}")?;
            }
            writeln!(out, ");")?;
        }
        writeln!(out, "END;")
    }

    pub(super) fn parse(&self, input: &mut &str) -> Option<Row> {
        if !consume(input, " (") {
            return None;
        }
        for (i, (name, _)) in self.columns().enumerate() {
            if (i != 0 && !consume(input, ", ")) || read_identifier(input)? != name {
                return None;
            }
        }
        if !consume(input, ") VALUES (") {
            return None;
        }
        let mut row = Vec::new();
        for (i, (_, kind)) in self.columns().enumerate() {
            if i != 0 && !consume(input, ", ") {
                return None;
            }
            row.push(decode_literal(kind, input)?);
        }
        (*input == ");").then_some(row)
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::{
        Limits, Link, LinkKind, RowSource, Sha256Digest, open, visit_payload,
    };
    use super::*;

    #[test]
    fn attachment_child_parent_key_allows_896_but_not_897_bytes() {
        let fixture = rfm_testkit::access::bundle("attachments");
        let oracle = open(fixture.dir()).unwrap().oracle;
        let id = oracle.tables[0].id;
        let mut plans = super::super::plan::plan(&oracle);
        for (over, kind) in [
            (0, SqlType::Int),
            (
                1,
                SqlType::Decimal {
                    precision: 9,
                    scale: 0,
                },
            ),
        ] {
            let plan = plans.get_mut(&id).unwrap();
            plan.kinds[0] = Some(kind);
            plan.kinds[1] = Some(SqlType::ShortText(446));
            let mut keys = ParentKeys::default();
            let mut read = visit_payload(
                fixture.dir(),
                &Limits::default(),
                true,
                |source, row, budget| {
                    if matches!(source, RowSource::Table { .. }) {
                        keys.record(plan, row, budget).unwrap();
                    }
                },
            )
            .unwrap();
            let parents = read.attachments.remove(&(id, 2)).unwrap();
            let built = build(plan, 2, "Invented".into(), parents, Some(&keys));
            if over == 0 {
                assert!(built.is_ok());
            } else {
                assert!(matches!(built, Err(ConverterCause::ParentKeyTooWide)));
            }
        }
    }

    #[test]
    fn attachment_literal_size_guard_includes_its_limit() {
        // The reader's stricter encoded-line cap prevents this much text in a real part.
        for over in 0..=1 {
            let text = Cell::Text(vec![u16::from(b'x'); MAX_LITERAL_ROW_BYTES - 3 + over]);
            let checked = check_literals([(SqlType::LongText, &text)]);
            assert!(if over == 0 {
                checked.is_ok()
            } else {
                matches!(checked, Err(ConverterCause::LiteralRowTooLarge))
            });
        }
    }

    #[test]
    fn attachment_parent_key_indexes_charge_short_keys() {
        let fixture = rfm_testkit::access::bundle("attachments");
        let oracle = open(fixture.dir()).unwrap().oracle;
        let plans = super::super::plan::plan(&oracle);
        let plan = &plans[&oracle.tables[0].id];
        let row = [text(Some("1".into())), text(Some(String::new()))];
        let budget = ReadBudget::new(16, 1000);
        let mut keys = ParentKeys::default();
        assert!(matches!(
            keys.record(plan, &row, &budget),
            Err(super::super::super::Error::Budget(_))
        ));
        assert!(keys.keys.is_empty() && keys.sql.is_empty());
    }

    #[test]
    fn refuses_all_children_for_missing_key_or_child_name_collision() {
        let fixture = rfm_testkit::access::bundle("attachments");
        let mut oracle = open(fixture.dir()).unwrap().oracle;
        let id = oracle.tables[0].id;
        let indexes = std::mem::take(&mut oracle.tables[0].indexes);
        let check = |oracle: &Oracle, expected: &[usize], cause: &str| {
            let mut plans = super::super::plan::plan(oracle);
            let mut keys = ParentKeys::default();
            let mut bundle = visit_payload(
                fixture.dir(),
                &Limits::default(),
                true,
                |source, row, budget| {
                    if matches!(source, RowSource::Table { .. }) {
                        keys.record(&plans[&id], row, budget).unwrap();
                    }
                },
            )
            .unwrap();
            assert!(prepare(oracle, &mut bundle, &mut plans, &[(id, keys)].into()).is_empty());
            assert_eq!(
                plans[&id].reasons,
                expected
                    .iter()
                    .map(|&i| (codes::SQL_COMPLEX_FIELD, Some(i)))
                    .collect()
            );
            for i in expected {
                assert_eq!(
                    serde_json::to_value(plans[&id].attachment_refusals.get(i)).unwrap(),
                    serde_json::json!({ "kind": "converter", "cause": cause })
                );
            }
        };
        check(&oracle, &[2, 3], "unsupportedParentKey");
        oracle.tables[0].indexes = indexes;
        oracle.links.push(Link {
            name: "Documents__Files__attachments".into(),
            kind: LinkKind::Access,
            digest: Sha256Digest::of(b"invented connection"),
        });
        check(&oracle, &[2], "childNameCollision");
    }

    #[test]
    fn refuses_long_and_overlapping_generated_child_names() {
        let parent = "a".repeat(128 - name("", "Files").len());
        assert!(!bad_name(&name(&parent, "Files")));
        assert!(bad_name(&name(&parent, "FilesX")));
        let fixture = rfm_testkit::access::bundle("attachments");
        let mut oracle = open(fixture.dir()).unwrap().oracle;
        let id = oracle.tables[0].id;
        oracle.tables[0].name = "a".repeat(120);
        oracle.tables[0].fields[2].name = "invented".to_owned();
        let mut second = oracle.tables[0].clone();
        second.id = serde_json::from_str("\"t0002\"").unwrap();
        second.name = "Docs".to_owned();
        second.fields[2].name = "nested__Files".to_owned();
        oracle.tables.push(second);
        for long in [true, false] {
            if !long {
                oracle.tables[0].name = "Docs__nested".to_owned();
                oracle.tables[0].fields[2].name = "Files".to_owned();
            }
            let mut plans = super::super::plan::plan(&oracle);
            let mut keys = ParentKeys::default();
            let mut bundle = visit_payload(
                fixture.dir(),
                &Limits::default(),
                true,
                |source, row, budget| {
                    if matches!(source, RowSource::Table { .. }) {
                        keys.record(&plans[&id], row, budget).unwrap();
                    }
                },
            )
            .unwrap();
            assert!(prepare(&oracle, &mut bundle, &mut plans, &[(id, keys)].into()).is_empty());
            assert!(
                plans[&id]
                    .reasons
                    .contains(&(codes::SQL_COMPLEX_FIELD, Some(2)))
            );
            let cause = if long {
                "invalidChildName"
            } else {
                "childNameCollision"
            };
            assert_eq!(
                serde_json::to_value(plans[&id].attachment_refusals.get(&2)).unwrap(),
                serde_json::json!({ "kind": "converter", "cause": cause })
            );
        }
    }
}
