use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::io::{self, BufRead as _, BufReader, Read as _};
use std::path::Path;

#[cfg(test)]
use super::super::Row;
use super::super::{
    Cell, Error as BundleError, Limits, Oracle, QueryId, ReadBudget, RowSource, Sha256Digest,
    TableId, bundle_budget, rows::hash_cells, visit_payload,
};
use super::{
    Error, SCRIPT,
    child_sql::Child,
    plan::TablePlan,
    proof::{self, Counts, Side, occurrence_at},
    query::{self, View},
    read::consume,
    sql::{self, identifier},
};

#[cfg(test)]
mod accounting_tests;
#[cfg(test)]
mod indexed_tests;
#[cfg(test)]
pub(super) use accounting_tests::{limit_preflight_reads, with_preflight_reads};

const SCHEMA: &str = "CREATE SCHEMA [rfm_query];\n";
const MATCHES: u64 = 250_000;
const LOCAL_STEPS: u64 = 128_000_000;
const SHARED_STEPS: u64 = 512_000_000;
const LOCAL_BYTES: u64 = 192 << 20;
const SHARED_BYTES: u64 = 384 << 20;
const PREFLIGHT_BYTES: u64 = 2 << 30;
const DECODE_BYTES: u64 = 64 << 10;
type Bag = BTreeMap<(QueryId, Sha256Digest), Counts>;
type ColumnCharges = BTreeMap<(TableId, usize), u64>;

#[derive(Debug, Default)]
pub(super) struct EvalWork {
    scratch: usize,
    pub(super) steps: u64,
    step_limit: Option<u64>,
}

impl EvalWork {
    fn step(&mut self, steps: u64) -> Result<(), BundleError> {
        let next = self.steps + steps;
        if let Some(limit) = self.step_limit
            && next > limit
        {
            return Err(rfm_bounded::budget::Spent::Steps { limit }.into());
        }
        self.steps = next;
        Ok(())
    }
}

#[derive(Debug, Default)]
pub(super) struct Reservation {
    pub(super) columns: ColumnCharges,
    pub(super) eval: EvalWork,
    bag_bytes: u64,
}

pub(super) fn failure_cause(error: &Error) -> &'static str {
    match error {
        Error::ChangedBundle
        | Error::Bundle(
            BundleError::DigestMismatch(_)
            | BundleError::PackageLength
            | BundleError::RowCount { .. }
            | BundleError::RowHash { .. },
        ) => "bundleChanged",
        Error::Bundle(
            BundleError::Budget(_)
            | BundleError::OracleLimit(_)
            | BundleError::ByteLimit(_)
            | BundleError::RowLimit(_),
        ) => "queryProofLimit",
        Error::OccurrenceOverflow => "queryProofOverflow",
        _ => "queryProofUnreadable",
    }
}

fn files(
    views: &BTreeMap<QueryId, View<'_>>,
    plans: &BTreeMap<TableId, TablePlan<'_>>,
    children: &BTreeMap<String, Child>,
) -> Vec<String> {
    let parents = plans
        .iter()
        .filter(|(_, p)| p.reasons.is_empty())
        .map(|(id, _)| id.to_string());
    let tables: Vec<_> = parents
        .chain(children.values().map(|c| c.id.clone()))
        .collect();
    [
        "Check\\schema.sql".to_owned(),
        "Views\\schema.sql".to_owned(),
    ]
    .into_iter()
    .chain(tables.iter().map(|id| format!("Tables\\{id}.sql")))
    .chain(views.keys().map(|id| format!("Views\\{id}.sql")))
    .chain(tables.iter().map(|id| format!("Check\\{id}.sql")))
    .chain(views.keys().map(|id| format!("Check\\{id}.sql")))
    .collect()
}

fn project_file(files: &[String]) -> String {
    let mut model = sql::PROJECT.replace(
        "<Name>",
        "<EnableDefaultSqlItems>false</EnableDefaultSqlItems>\n    <Name>",
    );
    let mut items = String::new();
    for path in files {
        let _ = writeln!(items, "    <Build Include=\"{path}\" />");
    }
    model.insert_str(model.find("    <PostDeploy").unwrap_or_default(), &items);
    model
}

fn slots<'a>(view: &'a View<'_>) -> impl Iterator<Item = (usize, usize)> + 'a {
    view.fields
        .iter()
        .map(|&i| (0, i))
        .chain(view.join.iter().flat_map(|j| j.slots.iter().copied()))
}

fn hash_sql(view: &View<'_>, plans: &[&TablePlan<'_>]) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let columns = &view
        .query
        .result
        .as_ref()
        .ok_or(io::ErrorKind::InvalidData)?
        .columns;
    sql::hash_view(
        &mut bytes,
        view.query.id,
        "rfm_query",
        &view.query.name,
        slots(view).zip(columns).map(|((s, i), col)| {
            (
                plans[s].kinds[i].ok_or(io::ErrorKind::InvalidData),
                col.name.as_str(),
            )
        }),
    )?;
    Ok(bytes)
}

fn view_plans<'a, 'p>(
    view: &View<'_>,
    plans: &'p BTreeMap<TableId, TablePlan<'a>>,
) -> Vec<&'p TablePlan<'a>> {
    view.join.as_ref().map_or_else(
        || vec![&plans[&view.table]],
        |j| j.tables.iter().map(|id| &plans[id]).collect(),
    )
}

fn view_sql(view: &View<'_>, plans: &[&TablePlan<'_>]) -> io::Result<String> {
    const SOURCE: [&str; 5] = ["s", "r", "t", "u", "v"];
    let slot = |(s, i): (usize, usize)| {
        format!(
            "{}.{}",
            SOURCE[s],
            identifier(&plans[s].table.fields[i].name)
        )
    };
    let columns = &view
        .query
        .result
        .as_ref()
        .ok_or(io::ErrorKind::InvalidData)?
        .columns;
    let fields = slots(view)
        .zip(columns)
        .map(|(field, col)| format!("{} AS {}", slot(field), identifier(&col.name)))
        .collect::<Vec<_>>()
        .join(", ");
    let mut sql = format!(
        "CREATE VIEW [rfm_query].{} AS\nSELECT {fields} FROM [dbo].{} AS s",
        identifier(&view.query.name),
        identifier(&plans[0].table.name)
    );
    if let Some(join) = &view.join {
        for &[left, right] in &join.edges {
            let _ = write!(
                sql,
                " INNER JOIN [dbo].{} AS {} ON {} = {}",
                identifier(&plans[right.0].table.name),
                SOURCE[right.0],
                slot(left),
                slot(right)
            );
        }
    }
    sql.push_str(";\n");
    Ok(sql)
}

pub(super) fn emit(
    project: &Path,
    views: &BTreeMap<QueryId, View<'_>>,
    plans: &BTreeMap<TableId, TablePlan<'_>>,
    children: &BTreeMap<String, Child>,
) -> Result<(), Error> {
    fs::create_dir(project.join("Views"))?;
    fs::write(project.join("Views").join("schema.sql"), SCHEMA)?;
    for (&id, view) in views {
        let name = format!("{id}.sql");
        let sources = view_plans(view, plans);
        fs::write(project.join("Views").join(&name), view_sql(view, &sources)?)?;
        fs::write(project.join("Check").join(&name), hash_sql(view, &sources)?)?;
    }
    fs::write(
        project.join("database.sqlproj"),
        project_file(&files(views, plans, children)),
    )?;
    Ok(())
}

pub(super) fn withhold(project: &Path) -> Result<(), Error> {
    match fs::remove_dir_all(project.join("Views")) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    for entry in fs::read_dir(project.join("Check"))? {
        let entry = entry?;
        if entry
            .file_name()
            .to_str()
            .is_some_and(|name| name.starts_with('q') && name.ends_with(".sql"))
        {
            fs::remove_file(entry.path())?;
        }
    }
    fs::write(project.join("database.sqlproj"), sql::PROJECT)?;
    Ok(())
}

fn open_regular(path: &Path) -> io::Result<fs::File> {
    if !fs::symlink_metadata(path)?.is_file() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    fs::File::open(path)
}

fn read(path: &Path, max: usize) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    open_regular(path)?
        .take(max as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > max {
        Err(io::ErrorKind::InvalidData.into())
    } else {
        Ok(bytes)
    }
}

fn observed(mut sql: &str, view: &View<'_>, plan: &TablePlan<'_>) -> Option<Vec<usize>> {
    if !consume(&mut sql, "CREATE VIEW [rfm_query].")
        || proof::identifier(&mut sql)? != view.query.name
        || !consume(&mut sql, " AS\nSELECT ")
    {
        return None;
    }
    let mut fields = Vec::new();
    let columns = &view.query.result.as_ref()?.columns;
    for (n, column) in columns.iter().enumerate() {
        if (n != 0 && !consume(&mut sql, ", ")) || !consume(&mut sql, "s.") {
            return None;
        }
        let source = proof::identifier(&mut sql)?;
        let mut names = plan.table.fields.iter().filter(|f| f.in_row);
        fields.push(names.position(|f| f.name == source)?);
        if !consume(&mut sql, " AS ")
            || proof::identifier(&mut sql)? != column.name
            || source != column.name
        {
            return None;
        }
    }
    (consume(&mut sql, " FROM [dbo].")
        && proof::identifier(&mut sql)? == plan.table.name
        && sql == " AS s;\n")
        .then_some(fields)
}

fn observed_join(
    mut sql: &str,
    view: &View<'_>,
    join: &query::Join,
    plans: &[&TablePlan<'_>],
) -> Option<()> {
    let alias = |sql: &mut &str| {
        let (name, rest) = sql.split_at_checked(1)?;
        *sql = rest;
        ["s", "r", "t", "u", "v"].iter().position(|&a| a == name)
    };
    let field = |sql: &mut &str| {
        let a = alias(sql)?;
        consume(sql, ".").then_some(())?;
        Some((a, proof::identifier(sql)?))
    };
    let source = |sql: &mut &str, s: usize, declared: &mut [Option<usize>; 5]| {
        if !consume(sql, "[dbo].")
            || proof::identifier(sql)? != plans[s].table.name
            || !consume(sql, " AS ")
        {
            return None;
        }
        let a = alias(sql)?;
        (a == s && declared[a].replace(s).is_none()).then_some(())
    };
    let matches =
        |(a, name): &(usize, String), (s, i): (usize, usize), declared: &[Option<usize>; 5]| {
            declared[*a] == Some(s) && *name == plans[s].table.fields[i].name
        };
    if !consume(&mut sql, "CREATE VIEW [rfm_query].")
        || proof::identifier(&mut sql)? != view.query.name
        || !consume(&mut sql, " AS\nSELECT ")
    {
        return None;
    }
    let mut outputs = Vec::new();
    loop {
        let f = field(&mut sql)?;
        consume(&mut sql, " AS ").then_some(())?;
        outputs.push((f, proof::identifier(&mut sql)?));
        if !consume(&mut sql, ", ") {
            break;
        }
        if outputs.len() == 255 {
            return None;
        }
    }
    if !consume(&mut sql, " FROM ") {
        return None;
    }
    let mut declared = [None; 5];
    source(&mut sql, 0, &mut declared)?;
    let mut edges = join.edges.iter();
    while consume(&mut sql, " INNER JOIN ") {
        let &[left, right] = edges.next()?;
        source(&mut sql, right.0, &mut declared)?;
        consume(&mut sql, " ON ").then_some(())?;
        let a = field(&mut sql)?;
        consume(&mut sql, " = ").then_some(())?;
        let b = field(&mut sql)?;
        if !matches(&a, left, &declared) || !matches(&b, right, &declared) {
            return None;
        }
    }
    let columns = &view.query.result.as_ref()?.columns;
    (edges.next().is_none()
        && sql == ";\n"
        && outputs.len() == join.slots.len()
        && outputs.len() == columns.len()
        && outputs
            .iter()
            .zip(&join.slots)
            .zip(columns)
            .all(|(((field, label), &slot), column)| {
                matches(field, slot, &declared) && *label == column.name
            }))
    .then_some(())
}

fn row_slot(plan: &TablePlan<'_>, field: usize) -> usize {
    plan.table.fields[..field]
        .iter()
        .filter(|f| f.in_row)
        .count()
}

fn selections(join: &query::Join, plans: &[&TablePlan<'_>]) -> Vec<BTreeSet<usize>> {
    let mut fields = vec![BTreeSet::new(); plans.len()];
    for &(table, field) in join.slots.iter().chain(join.edges.iter().flatten()) {
        fields[table].insert(row_slot(plans[table], field));
    }
    fields
}

#[derive(Default)]
struct StagedRows {
    // Ordinals in the fully decoded row, not schema field positions.
    fields: BTreeSet<usize>,
    columns: Vec<Vec<Cell>>,
    charged: Vec<u64>,
    len: usize,
    steps: Vec<u64>,
}

impl StagedRows {
    fn allocate(&mut self, count: u64, budget: &ReadBudget) -> Result<(), BundleError> {
        let bytes = count * size_of::<Cell>().max(32) as u64;
        budget.charge(bytes * self.fields.len() as u64)?;
        self.charged = vec![bytes; self.fields.len()];
        self.steps = vec![0; self.fields.len()];
        self.columns = self
            .fields
            .iter()
            .map(|_| Vec::with_capacity(count as usize))
            .collect();
        Ok(())
    }

    fn push(&mut self, row: &[Cell], budget: &ReadBudget) -> Result<(), BundleError> {
        for (((&field, column), charge), steps) in self
            .fields
            .iter()
            .zip(&mut self.columns)
            .zip(&mut self.charged)
            .zip(&mut self.steps)
        {
            let cell = &row[field];
            let bytes = if matches!(cell, Cell::Null) {
                0
            } else {
                (cell_bytes(cell) + 8).next_multiple_of(16).max(32) as u64
            };
            budget.charge(bytes)?;
            *charge += bytes;
            *steps += hash_work(cell);
            column.push(cell.clone());
        }
        self.len += 1;
        Ok(())
    }

    fn column(&self, slot: usize) -> &[Cell] {
        if self.len == 0 {
            &[]
        } else {
            &self.columns[slot]
        }
    }

    fn slot(&self, field: usize) -> usize {
        debug_assert!(self.fields.contains(&field));
        self.fields.range(..field).count()
    }
}

fn select_join(
    rows: &mut BTreeMap<TableId, StagedRows>,
    join: &query::Join,
    plans: &[&TablePlan<'_>],
) {
    for (&table, fields) in join.tables.iter().zip(selections(join, plans)) {
        rows.entry(table).or_default().fields.extend(fields);
    }
}

#[cfg(test)]
fn evaluate(
    join: &query::Join,
    plans: &[&TablePlan<'_>],
    rows: &[&StagedRows],
    count: u64,
    mut add: impl FnMut(&[&Cell]) -> Result<(), Error>,
) -> Result<bool, Error> {
    evaluate_indexed(
        join,
        plans,
        rows,
        count,
        (usize::MAX, MATCHES),
        &mut EvalWork::default(),
        |_, cells| add(cells),
    )
}

fn index_key(cell: &Cell) -> io::Result<Option<&[u16]>> {
    match cell {
        Cell::Null => Ok(None),
        Cell::Text(key) => Ok(Some(key)),
        Cell::Binary(_) => Err(io::ErrorKind::InvalidData.into()),
    }
}

fn evaluate_indexed(
    join: &query::Join,
    plans: &[&TablePlan<'_>],
    rows: &[&StagedRows],
    count: u64,
    (scratch_limit, match_limit): (usize, u64),
    work: &mut EvalWork,
    mut add: impl FnMut([usize; 5], &[&Cell]) -> Result<(), Error>,
) -> Result<bool, Error> {
    let slot = |s: usize, i| rows[s].slot(row_slot(plans[s], i));
    let slots: Vec<_> = join.slots.iter().map(|&(s, i)| (s, slot(s, i))).collect();
    for ((plan, rows), fields) in plans.iter().zip(rows).zip(selections(join, plans)) {
        if plan
            .table
            .rows
            .as_ref()
            .is_none_or(|r| r.count != rows.len as u64)
        {
            return Ok(false);
        }
        if rows.len != 0 {
            work.step(
                rows.len as u64
                    + fields
                        .iter()
                        .map(|&f| rows.steps[rows.slot(f)])
                        .sum::<u64>(),
            )?;
        }
    }
    let bytes = |identities, index| {
        identities * size_of::<[usize; 5]>()
            + index * size_of::<(&[u16], usize)>()
            + slots.len() * size_of::<&Cell>()
    };
    let scratch = |work: &mut EvalWork, identities, index| {
        let bytes = bytes(identities, index);
        work.scratch = work.scratch.max(bytes);
        if bytes > scratch_limit {
            return Err(BundleError::from(rfm_bounded::budget::Spent::Bytes {
                limit: scratch_limit as u64,
            }));
        }
        Ok(())
    };
    scratch(work, rows[0].len, 0)?;
    let mut left: Vec<_> = (0..rows[0].len).map(|i| [i, 0, 0, 0, 0]).collect();
    let mut line = Vec::with_capacity(slots.len());
    for (n, &[(a, i), (b, j)]) in join.edges.iter().enumerate() {
        let (i, j) = (slot(a, i), slot(b, j));
        let final_edge = n + 1 == join.edges.len();
        let keys = rows[b].column(j);
        let entries = keys.iter().filter(|c| !matches!(c, Cell::Null)).count();
        scratch(work, left.capacity(), entries)?;
        let levels = bit_length(entries.saturating_sub(1));
        work.step(entries as u64 * (1 + 8 * levels))?;
        let mut index = Vec::with_capacity(entries);
        for (r, cell) in keys.iter().enumerate() {
            if let Some(key) = index_key(cell)? {
                index.push((key, r));
            }
        }
        index.sort_unstable();
        let mut next = Vec::new();
        let mut hits = 0;
        for identity in &left {
            let Some(key) = index_key(&rows[a].columns[i][identity[a]])? else {
                continue;
            };
            work.step(2 * bit_length(entries))?;
            let first = index.partition_point(|(other, _)| *other < key);
            let equal = index[first..].partition_point(|(other, _)| *other == key);
            hits += equal as u64;
            if hits > match_limit {
                return Err(BundleError::OracleLimit("join matches").into());
            }
            if final_edge && hits > count {
                return Ok(false);
            }
            for &(_, r) in &index[first..first + equal] {
                work.step(1)?;
                let mut occurrence = *identity;
                occurrence[b] = r;
                if final_edge {
                    line.clear();
                    line.extend(
                        slots
                            .iter()
                            .map(|&(s, i)| &rows[s].columns[i][occurrence[s]]),
                    );
                    work.step(line.iter().map(|cell| 1 + hash_work(cell)).sum())?;
                    add(occurrence, &line)?;
                } else {
                    if next.len() == next.capacity() {
                        let new = (next.capacity() * 2).max(4);
                        scratch(work, left.capacity() + next.capacity() + new, entries)?;
                        next.reserve_exact(new - next.len());
                    }
                    next.push(occurrence);
                }
            }
        }
        if final_edge {
            return Ok(hits == count);
        }
        left = next;
    }
    Ok(false)
}

fn bit_length(n: usize) -> u64 {
    u64::from(usize::BITS - n.leading_zeros())
}

fn hash_work(cell: &Cell) -> u64 {
    (9 + cell_bytes(cell)).div_ceil(64) as u64
}

pub(super) fn input_rows(plans: &[&TablePlan<'_>]) -> u64 {
    plans
        .iter()
        .filter_map(|p| p.table.rows.as_ref())
        .map(|r| r.count)
        .sum()
}

pub(super) enum PreflightFailure {
    Limit(&'static str),
    Unreadable,
}

#[derive(Default)]
pub(super) struct JoinPool {
    columns: ColumnCharges,
    bytes: u64,
    scratch: u64,
    read: u64,
    steps: u64,
}

fn merge_columns(columns: &mut ColumnCharges, reservation: &Reservation) {
    for (&column, &bytes) in &reservation.columns {
        let n = columns.entry(column).or_default();
        *n = (*n).max(bytes);
    }
}

impl JoinPool {
    fn admit(&mut self, r: &Reservation) -> Result<(), PreflightFailure> {
        let extra: u64 = r
            .columns
            .iter()
            .map(|(key, n)| n.saturating_sub(self.columns.get(key).copied().unwrap_or(0)))
            .sum();
        let bytes = self.bytes + extra + r.bag_bytes;
        let scratch = self.scratch.max(r.eval.scratch as u64);
        if bytes + scratch + DECODE_BYTES > SHARED_BYTES {
            return Err(PreflightFailure::Limit("joinShared"));
        }
        merge_columns(&mut self.columns, r);
        self.bytes = bytes;
        self.scratch = scratch;
        Ok(())
    }
}

fn read_staged(
    source: impl io::Read,
    max: u64,
    mut record: impl FnMut(&str) -> Result<(), PreflightFailure>,
) -> Result<(), PreflightFailure> {
    use PreflightFailure::Unreadable;
    let mut input = BufReader::new(source.take(max + 1));
    let mut raw = String::new();
    let mut total = 0;
    let mut result = Ok(());
    loop {
        raw.clear();
        let bytes = input.read_line(&mut raw).map_err(|_| Unreadable)?;
        if bytes == 0 {
            return result;
        }
        total += bytes as u64;
        if total > max {
            return Err(Unreadable);
        }
        // Bad encoding or growth anywhere in the file outranks a row error.
        if result.is_ok() {
            result = record(raw.lines().next().unwrap_or_default());
        }
    }
}

pub(super) fn preflight(
    join: &query::Join,
    plans: &[&TablePlan<'_>],
    spool: &Path,
    count: u64,
    pool: &mut JoinPool,
) -> Result<Option<Reservation>, PreflightFailure> {
    use PreflightFailure::{Limit, Unreadable};
    if input_rows(plans) > 500_000 {
        return Err(Limit("joinRows"));
    }
    if count > MATCHES {
        return Err(Limit("joinMatches"));
    }
    let entries: Vec<_> = plans
        .iter()
        .map(|p| p.table.rows.as_ref())
        .collect::<Option<_>>()
        .ok_or(Unreadable)?;
    let (local_bytes, local_steps) = (LOCAL_BYTES, LOCAL_STEPS);
    #[cfg(test)]
    let (local_bytes, local_steps) = accounting_tests::local_caps(local_bytes, local_steps);
    let projected = ReadBudget::new(local_bytes - DECODE_BYTES, u64::MAX);
    let mut rows = Vec::new();
    let mut reservation = Reservation::default();
    for ((plan, entry), fields) in plans.iter().zip(entries).zip(selections(join, plans)) {
        let mut table = StagedRows {
            fields,
            ..StagedRows::default()
        };
        if entry.count > 0 {
            let file = spool.join(plan.table.id.to_string());
            let metadata = fs::symlink_metadata(&file).map_err(|_| Unreadable)?;
            if !metadata.is_file() {
                return Err(Unreadable);
            }
            let byte_size = metadata.len();
            if byte_size > PREFLIGHT_BYTES - pool.read {
                return Err(Limit("joinShared"));
            }
            pool.read += byte_size;
            let prefix = format!("    INSERT INTO [dbo].{}", identifier(&plan.table.name));
            let input = open_regular(&file).map_err(|_| Unreadable)?;
            table
                .allocate(entry.count, &projected)
                .map_err(|_| Limit("joinSize"))?;
            read_staged(input, byte_size, |mut line| {
                if table.len as u64 >= entry.count || !consume(&mut line, &prefix) {
                    return Err(Unreadable);
                }
                let row = proof::insert(plan, &mut line).ok_or(Unreadable)?;
                table.push(&row, &projected).map_err(|_| Limit("joinSize"))
            })?;
            if table.len as u64 != entry.count {
                return Err(Unreadable);
            }
        }
        rows.push(table);
    }
    let steps = local_steps.min(SHARED_STEPS - pool.steps);
    reservation.eval.step_limit = Some(steps);
    let scratch = local_bytes - DECODE_BYTES - projected.used().bytes;
    let result = evaluate_indexed(
        join,
        plans,
        &rows.iter().collect::<Vec<_>>(),
        count,
        (scratch as usize, MATCHES),
        &mut reservation.eval,
        |_, _| Ok(()),
    );
    pool.steps += reservation.eval.steps;
    let matched = result.map_err(|error| match error {
        Error::Io(_) => Unreadable,
        Error::Bundle(BundleError::OracleLimit("join matches")) => Limit("joinMatches"),
        Error::Bundle(BundleError::Budget(rfm_bounded::budget::Spent::Steps { .. }))
            if steps < local_steps =>
        {
            Limit("joinShared")
        }
        _ => Limit("joinSize"),
    })?;
    if !matched {
        return Ok(None);
    }
    reservation.bag_bytes = bag_bytes(count);
    if reservation.bag_bytes + reservation.eval.scratch as u64 > scratch {
        return Err(Limit("joinSize"));
    }
    reservation.columns = plans
        .iter()
        .zip(rows)
        .flat_map(|(p, r)| {
            r.fields
                .into_iter()
                .zip(r.charged)
                .map(move |(f, bytes)| ((p.table.id, f), bytes))
        })
        .collect();
    pool.admit(&reservation)?;
    #[cfg(test)]
    accounting_tests::capture_preflight(&reservation);
    Ok(Some(reservation))
}

fn cell_bytes(cell: &Cell) -> usize {
    match cell {
        Cell::Text(text) => 2 * text.len(),
        Cell::Binary(bytes) => bytes.len(),
        Cell::Null => 0,
    }
}

fn bag_bytes(count: u64) -> u64 {
    let entry = (2 * size_of::<((QueryId, Sha256Digest), Counts)>() + 64).max(176) as u64;
    count.saturating_mul(2 * entry)
}

#[derive(Default)]
struct QueryBags {
    single: Bag,
    joined: BTreeMap<QueryId, (Bag, ReadBudget)>,
}

impl QueryBags {
    fn add<'a>(
        &mut self,
        id: QueryId,
        cells: impl IntoIterator<Item = &'a Cell>,
        side: Side,
        budget: &ReadBudget,
    ) -> Result<(), Error> {
        if let Some((bag, cap)) = self.joined.get_mut(&id) {
            return occurrence_at(bag, (id, hash_cells(cells)), side, budget, Some(cap));
        }
        let hash = hash_cells(cells.into_iter().map_while(|cell| {
            budget.work(9 + cell_bytes(cell)).ok()?;
            Some(cell)
        }));
        budget.check().map_err(BundleError::from)?;
        proof::occurrence_work::<(QueryId, Sha256Digest)>(self.single.len(), budget)?;
        occurrence_at(&mut self.single, (id, hash), side, budget, None)
    }
}

fn expected(
    bundle: &Path,
    wanted: impl Fn(QueryId) -> bool,
    mut add: impl FnMut(QueryId, &[Cell]) -> Result<(), Error>,
) -> Result<Oracle, Error> {
    let mut result = Ok(());
    let read = visit_payload(bundle, &Limits::default(), false, |source, row, _| {
        if result.is_ok()
            && let RowSource::Query(q) = source
            && wanted(q.id)
        {
            result = add(q.id, row);
        }
    })?;
    result?;
    Ok(read.oracle)
}

/// Read the verified DAO row files and return query ID, digest and occurrence count.
/// This evidence is private; its rows come from the export, not the generated project.
///
/// # Errors
///
/// Returns [`Error`] if no IDs are given, an ID has no recorded result, or validation,
/// rereading or bounded occurrence accounting fails.
pub fn query_hashes(
    bundle: &Path,
    ids: &[QueryId],
) -> Result<Vec<(QueryId, Sha256Digest, u64)>, Error> {
    let ids: BTreeSet<_> = ids.iter().copied().collect();
    let mut bag = QueryBags::default();
    let budget = bundle_budget(bundle);
    let oracle = expected(
        bundle,
        |id| ids.contains(&id),
        |id, row| bag.add(id, row, Side::Expected, &budget),
    )?;
    if ids.is_empty()
        || oracle
            .queries
            .iter()
            .filter(|q| q.result.is_some() && ids.contains(&q.id))
            .count()
            != ids.len()
    {
        return Err(Error::MissingQueryResult);
    }
    Ok(bag
        .single
        .into_iter()
        .map(|((id, hash), count)| (id, hash, count.expected))
        .collect())
}

pub(super) fn prove(
    bundle: &Path,
    project: &Path,
    oracle: &Oracle,
    views: &BTreeMap<QueryId, View<'_>>,
    plans: &BTreeMap<TableId, TablePlan<'_>>,
    children: &BTreeMap<String, Child>,
    budget: &ReadBudget,
) -> Result<BTreeSet<QueryId>, Error> {
    budget.check().map_err(super::super::Error::from)?;
    let invalid = || io::ErrorKind::InvalidData;
    let files = files(views, plans, children);
    let model = project_file(&files);
    if read(&project.join("database.sqlproj"), model.len())? != model.as_bytes() {
        return Err(io::Error::from(invalid()).into());
    }
    let parents: BTreeSet<_> = views
        .values()
        .flat_map(|v| {
            v.join
                .as_ref()
                .map_or(std::slice::from_ref(&v.table), |j| j.tables.as_slice())
                .iter()
                .copied()
        })
        .collect();
    for id in parents {
        let mut ddl = Vec::new();
        sql::definition(&mut ddl, &plans[&id])?;
        if read(&project.join("Tables").join(format!("{id}.sql")), ddl.len())? != ddl {
            return Err(io::Error::from(invalid()).into());
        }
    }
    for dir in ["Tables", "Check", "Views"] {
        let want: BTreeSet<_> = files
            .iter()
            .filter_map(|file| file.strip_prefix(dir)?.strip_prefix('\\'))
            .collect();
        let actual: BTreeSet<_> = fs::read_dir(project.join(dir))?
            .map(|e| Ok(e?.file_name()))
            .collect::<io::Result<_>>()?;
        if !actual
            .iter()
            .map(|f| f.to_str())
            .eq(want.into_iter().map(Some))
        {
            return Err(io::Error::from(invalid()).into());
        }
    }
    if read(&project.join("Views").join("schema.sql"), SCHEMA.len())? != SCHEMA.as_bytes() {
        return Err(io::Error::from(invalid()).into());
    }
    let mut failed = BTreeSet::new();
    let mut by_table = BTreeMap::<TableId, Vec<_>>::new();
    let mut rows = BTreeMap::<TableId, StagedRows>::new();
    let mut bags = QueryBags::default();
    let mut columns = ColumnCharges::new();
    for (&id, view) in views {
        let plan = &plans[&view.table];
        let filename = format!("{id}.sql");
        let ddl = read(&project.join("Views").join(&filename), 512 * 1024)?;
        let text = std::str::from_utf8(&ddl).map_err(|_| io::Error::from(invalid()))?;
        let sources = view_plans(view, plans);
        let check = hash_sql(view, &sources)?;
        if read(&project.join("Check").join(&filename), check.len())? != check {
            failed.insert(id);
            continue;
        }
        if let Some(join) = &view.join {
            if let Some(reserved) = &join.reservation
                && observed_join(text, view, join, &sources).is_some()
            {
                bags.joined.insert(
                    id,
                    (Bag::new(), ReadBudget::new(reserved.bag_bytes, u64::MAX)),
                );
                select_join(&mut rows, join, &sources);
                merge_columns(&mut columns, reserved);
            } else {
                failed.insert(id);
            }
            continue;
        }
        if let Some(fields) = observed(text, view, plan) {
            by_table.entry(view.table).or_default().push((id, fields));
        } else {
            failed.insert(id);
        }
    }
    if expected(
        bundle,
        |id| views.contains_key(&id) && !failed.contains(&id),
        |id, row| bags.add(id, row, Side::Expected, budget),
    )? != *oracle
    {
        return Err(Error::ChangedBundle);
    }
    let active = plans
        .values()
        .filter(|p| p.reasons.is_empty())
        .map(|p| (p.table.name.as_str(), p))
        .collect();
    let projected = ReadBudget::new(columns.values().sum(), u64::MAX);
    proof::read_script(
        &project.join(SCRIPT),
        &active,
        children,
        |plan, row| {
            if let Some(cache) = rows.get_mut(&plan.table.id) {
                let count = plan.table.rows.as_ref().map_or(0, |r| r.count);
                if cache.len as u64 >= count {
                    return Err(io::Error::from(invalid()).into());
                }
                if cache.len == 0 {
                    cache.allocate(count, &projected)?;
                }
                cache.push(row, &projected)?;
            }
            if let Some(list) = by_table.get(&plan.table.id) {
                for (id, fields) in list {
                    bags.add(*id, fields.iter().map(|&i| &row[i]), Side::Actual, budget)?;
                }
            }
            Ok(())
        },
        |_, _| Ok(()),
    )?;
    #[cfg(test)]
    accounting_tests::inspect_proof(&rows);
    for (&id, view) in views {
        let Some((join, reserved)) = view
            .join
            .as_ref()
            .and_then(|j| Some((j, j.reservation.as_ref()?)))
        else {
            continue;
        };
        if failed.contains(&id) {
            continue;
        }
        let mut work = EvalWork {
            step_limit: Some(reserved.eval.steps),
            ..EvalWork::default()
        };
        #[cfg(test)]
        accounting_tests::apply_evaluator_fault(&mut work);
        if !evaluate_indexed(
            join,
            &view_plans(view, plans),
            &join.tables.iter().map(|t| &rows[t]).collect::<Vec<_>>(),
            view.query.result.as_ref().map_or(0, |q| q.count),
            (reserved.eval.scratch, MATCHES),
            &mut work,
            |_, cells| bags.add(id, cells.iter().copied(), Side::Actual, budget),
        )? || bags.joined[&id].0.values().any(|n| n.expected != n.actual)
        {
            failed.insert(id);
        }
        bags.joined.remove(&id);
    }
    failed.extend(
        bags.single
            .into_iter()
            .filter_map(|((id, _), n)| (n.expected != n.actual).then_some(id)),
    );
    Ok(failed)
}

#[cfg(test)]
mod tests {
    use super::super::super::{
        Column, FindingDetail, QueryResult, ValueType, inspect, open, rows::hash_row,
    };
    use super::super::{ReadBoundary, plan, query, write_project, write_project_with};
    use super::indexed_tests::evaluate_full as evaluate;
    use super::*;
    use rfm_testkit::{
        Fixture,
        access::{bundle, fixture},
    };

    #[test]
    fn staged_reader_validates_the_tail_before_returning_a_row_limit() {
        use PreflightFailure::{Limit, Unreadable};
        let input = "first\r\n\nlast\r";
        let mut lines = Vec::new();
        assert!(
            read_staged(input.as_bytes(), input.len() as u64, |line| {
                lines.push(line.to_owned());
                Ok(())
            })
            .is_ok()
        );
        assert_eq!(lines, ["first", "", "last\r"]);

        assert!(matches!(
            read_staged(&b"first\nlast"[..], 10, |_| Err(Limit("joinSize"))),
            Err(Limit("joinSize"))
        ));
        for (input, max) in [(&b"first\n\xff"[..], 7), (&b"first\nlast"[..], 9)] {
            let mut visits = 0;
            assert!(matches!(
                read_staged(input, max, |_| {
                    visits += 1;
                    Err(Limit("joinSize"))
                }),
                Err(Unreadable)
            ));
            assert_eq!(visits, 1);
        }
    }

    #[test]
    fn query_hashes_rejects_an_empty_request() {
        let bundle = bundle("synthetic3");
        assert!(matches!(
            query_hashes(bundle.dir(), &[]),
            Err(Error::MissingQueryResult)
        ));
    }

    #[test]
    fn query_sql_emitter_escapes_closing_brackets_in_view_names() {
        let bundle = bundle("synthetic3");
        let mut data = inspect(bundle.dir()).unwrap().bundle;
        data.oracle.queries[0].name = "Invented]View".into();
        let query = &data.oracle.queries[0];
        let table = data.oracle.tables[0].id;
        let views = BTreeMap::from([(
            query.id,
            View {
                query,
                table,
                fields: vec![0],
                join: None,
            },
        )]);
        let plans = plan::plan(&data.oracle);
        let output = Fixture::new("sentinel", b"");
        fs::create_dir(output.dir().join("Check")).unwrap();
        emit(output.dir(), &views, &plans, &BTreeMap::new()).unwrap();
        for (file, literal) in [
            (
                "Views/q0001.sql",
                "CREATE VIEW [rfm_query].[Invented]]View] AS",
            ),
            ("Check/q0001.sql", "FROM [rfm_query].[Invented]]View]"),
        ] {
            assert!(
                fs::read_to_string(output.dir().join(file))
                    .unwrap()
                    .contains(literal)
            );
        }
    }

    #[test]
    fn joined_project_proves_emission_and_withholds_every_view_on_a_staged_fault() {
        let source = bundle("synthetic4");
        let mut oracle = open(source.dir()).unwrap().oracle;
        let control = "SELECT ParcelId FROM Parcel";
        let q = &mut oracle.queries[0];
        q.sql = control.into();
        let result = q.result.as_mut().unwrap();
        result.columns.truncate(1);
        result.columns[0].name = "ParcelId".into();
        result.count = 3;
        result.sha256 = Sha256Digest::of(b"1\n2\n3\n");
        fs::write(source.dir().join("oracle").join(&result.file), b"1\n2\n3\n").unwrap();
        let q = &mut oracle.queries[1];
        let sql = "SELECT Parcel.ParcelId, Parcel.Remark, Crate.Label, Crate.CrateId FROM \
            (Parcel INNER JOIN Crate ON (Crate.CrateId = Parcel.CrateId)) ORDER BY Crate.Label";
        q.sql = sql.into();
        let package = fixture("synthetic4")
            .replace_file(
                "template/database/objects/queryCrateLabels.txt",
                format!("dbMemo \"SQL\" =\"{control}\"\r\n").into_bytes(),
            )
            .replace_file(
                "template/database/objects/queryParcelsPerCrate.txt",
                format!("dbMemo \"SQL\" =\"{sql}\"\r\n").into_bytes(),
            )
            .build();
        oracle.package.bytes = package.len() as u64;
        oracle.package.sha256 = Sha256Digest::of(&package);
        fs::write(source.dir().join("package.accdt"), package).unwrap();
        let rows = b"1\tfirst\tBlue\t1\n2\tsecond\tBlue\t1\n3\tthird\tGreen\t2\n";
        let result = q.result.as_mut().unwrap();
        result.count = 3;
        result.sha256 = Sha256Digest::of(rows);
        result.columns = [
            ("ParcelId", 4, ValueType::LongInteger),
            ("Remark", 10, ValueType::Text),
            ("Label", 10, ValueType::Text),
            ("CrateId", 4, ValueType::LongInteger),
        ]
        .map(|(name, type_code, value_type)| Column {
            name: name.into(),
            type_code,
            value_type,
            scale: None,
        })
        .to_vec();
        fs::write(source.dir().join("oracle").join(&result.file), rows).unwrap();
        fs::write(
            source.dir().join("oracle/oracle.json"),
            serde_json::to_string_pretty(&oracle).unwrap() + "\n",
        )
        .unwrap();

        let output = Fixture::new("sentinel", b"");
        let good = output.dir().join("good");
        let (report, charges) =
            accounting_tests::proof_columns(|| write_project(source.dir(), &good).unwrap());
        assert_eq!(
            [
                charges[&(oracle.tables[0].id, 0)],
                charges[&(oracle.tables[1].id, 0)]
            ],
            [128, 192],
            "proof slot charge uses the verified count for each table"
        );
        let join = serde_json::to_value(&report.queries[1]).unwrap();
        assert_eq!(join["state"], "offlineMatched");
        assert_eq!(join["rows"], 3);
        assert_eq!(join["proof"], "offlineJoinEvaluation");
        assert_eq!(
            join["columns"],
            serde_json::json!([
                {"table":"t0002","field":"ParcelId"}, {"table":"t0002","field":"Remark"},
                {"table":"t0001","field":"Label"}, {"table":"t0001","field":"CrateId"}
            ])
        );
        assert_eq!(join["orderBy"][0]["table"], "t0001");
        assert_eq!(report.queries[0].state, "offlineMatched");
        accounting_tests::shorten_evaluator(|| {
            let short = output.dir().join("one-step-short");
            let report = write_project(source.dir(), &short).unwrap();
            assert!(report.published);
            assert!(
                report
                    .queries
                    .iter()
                    .all(|q| q.reasons.iter().any(|r| r.cause == "queryProofLimit")),
                "one step short in a plain join withholds every view: {:?}",
                report.queries
            );
            assert!(!short.join("Views/q0002.sql").exists());
        });
        let view = "Views/q0002.sql";
        assert_eq!(
            fs::read_to_string(good.join(view)).unwrap(),
            concat!(
                "CREATE VIEW [rfm_query].[ParcelsPerCrate] AS\n",
                "SELECT s.[ParcelId] AS [ParcelId], s.[Remark] AS [Remark], r.[Label] AS [Label], ",
                "r.[CrateId] AS [CrateId] FROM [dbo].[Parcel] AS s INNER JOIN [dbo].[Crate] AS r ",
                "ON s.[CrateId] = r.[CrateId];\n"
            )
        );
        let mut unexpected = Vec::new();
        for (case, path, from, to) in [
            (
                "equal-key-source",
                view,
                "r.[CrateId] AS [CrateId]",
                "s.[CrateId] AS [CrateId]",
            ),
            ("left", view, " INNER JOIN ", " LEFT JOIN "),
            ("edge", view, " = r.[CrateId]", " = r.[Kind]"),
            ("distinct", view, "SELECT ", "SELECT DISTINCT "),
            (
                "right-ddl",
                "Tables/t0001.sql",
                "nvarchar(40)",
                "nvarchar(41)",
            ),
            ("same-count", SCRIPT, "N'second'", "N'wrong'"),
            ("too-few", SCRIPT, "2, 1, N'second'", "2, 9, N'second'"),
            ("too-many", SCRIPT, "2, N'Green'", "1, N'Green'"),
            ("unpublished", SCRIPT, "N'second'", "N'wrong'"),
        ] {
            let out = output.dir().join(case);
            let before = if case == "unpublished" {
                ReadBoundary::Proof
            } else {
                ReadBoundary::Queries
            };
            let report = write_project_with(source.dir(), &out, |boundary, project| {
                if boundary == before {
                    let path = project.join(path);
                    let text = fs::read_to_string(&path).unwrap();
                    assert_eq!(text.matches(from).count(), 1, "{case}");
                    fs::write(path, text.replacen(from, to, 1)).unwrap();
                }
            })
            .unwrap();
            let joined = serde_json::to_value(&report.queries[1]).unwrap();
            let clean = ["proof", "columns", "orderBy", "live", "rows"]
                .iter()
                .all(|key| joined.get(key).is_none());
            let saw = if case == "unpublished" {
                !report.published
                    && !out.exists()
                    && report
                        .queries
                        .iter()
                        .all(|q| q.reasons.iter().any(|r| r.cause == "tablesNotPublished"))
            } else {
                let expected = match case {
                    "right-ddl" => ["queryProofUnreadable"; 2],
                    _ => ["withheldAfterQueryProof", "queryProof"],
                };
                report.published
                    && report.query_proof_failed()
                    && !out.join("Views").exists()
                    && out.join(SCRIPT).exists()
                    && out.join("Tables/t0001.sql").exists()
                    && report.queries.iter().zip(expected).all(|(q, why)| {
                        q.state == "refused"
                            && q.live.is_none()
                            && q.reasons.iter().any(|r| r.cause == why)
                    })
            };
            if !saw || !clean {
                unexpected.push((case, joined));
            }
        }
        assert!(
            unexpected.is_empty(),
            "wrong proof decisions: {unexpected:?}"
        );
    }

    #[test]
    fn joined_rows_use_a_non_null_equality_and_keep_all_occurrences() {
        let f = bundle("synthetic4");
        let mut oracle = open(f.dir()).unwrap().oracle;
        let mut out_of_row = oracle.tables[1].fields[0].clone();
        out_of_row.in_row = false;
        oracle.tables[1].fields.insert(1, out_of_row);
        let q = &mut oracle.queries[1];
        q.result.as_mut().unwrap().count = 4;
        for table in &mut oracle.tables {
            table.rows.as_mut().unwrap().count = 4;
        }
        let join = query::Join {
            tables: vec![oracle.tables[1].id, oracle.tables[0].id],
            edges: vec![[(0, 2), (1, 0)]],
            slots: vec![(0, 3), (1, 1)],
            reservation: None,
        };
        let plans = plan::plan(&oracle);
        let pair = [&plans[&oracle.tables[1].id], &plans[&oracle.tables[0].id]];
        let view = View {
            query: &oracle.queries[1],
            table: pair[0].table.id,
            fields: vec![],
            join: None,
        };
        let text = |s: &str| Cell::Text(s.encode_utf16().collect());
        let l = [Some("7"), Some("7"), Some("8"), None]
            .map(|key| vec![text("1"), key.map_or(Cell::Null, text), text("L")]);
        let r = [
            (Some("7"), "R1"),
            (Some("7"), "R2"),
            (Some("9"), "R3"),
            (None, "R4"),
        ]
        .map(|(key, label)| vec![key.map_or(Cell::Null, text), text(label)]);
        let mut bag = QueryBags::default();
        let budget = ReadBudget::new(1_000_000, 1_000_000);
        assert!(
            evaluate(&join, &pair, &[&l, &r], 4, |cells| bag.add(
                view.query.id,
                cells.iter().copied(),
                Side::Actual,
                &budget
            ),)
            .unwrap()
        );
        assert_eq!(bag.single.len(), 2);
        for label in ["R1", "R2"] {
            assert_eq!(
                bag.single[&(view.query.id, hash_row(&[text("L"), text(label)]))].actual,
                2
            );
        }
    }

    #[test]
    fn access_recorded_join_tree_keeps_ordinal_values_and_swapped_labels() {
        let source = bundle("query-join-tree");
        let out = Fixture::new("sentinel", b"");
        let project = out.dir().join("project");
        let report = write_project(source.dir(), &project).unwrap();
        let queries = serde_json::to_value(&report.queries).unwrap();
        let queries = queries.as_array().unwrap();
        let outcomes = [
            ("refused", 0),
            ("offlineMatched", 9),
            ("offlineMatched", 9),
            ("offlineMatched", 17),
            ("offlineMatched", 17),
            ("schemaOnly", 0),
            ("offlineMatched", 5),
            ("refused", 0),
            ("refused", 0),
        ];
        assert!(report.published);
        assert_eq!(queries.len(), outcomes.len());
        for (i, (query, (state, rows))) in queries.iter().zip(outcomes).enumerate() {
            assert_eq!(query["id"], format!("q{:04}", i + 1));
            assert_eq!(
                query["state"],
                state,
                "query #{}; published views: {}; proof: {:?}",
                i + 1,
                project.join("Views").is_dir(),
                report.queries[i].reasons
            );
            assert_eq!(query["rows"].as_u64().unwrap_or(0), rows);
        }
        assert_eq!(
            queries[0]["reasons"][0],
            serde_json::json!({"code":"ACC0715","cause":"alias"})
        );
        assert_eq!(
            queries[1]["columns"],
            serde_json::json!([
                {"table":"t0001","field":"AId"}, {"table":"t0002","field":"BId"},
                {"table":"t0003","field":"CId"}, {"table":"t0001","field":"ToB","alias":"Alt"},
                {"table":"t0001","field":"Alt","alias":"ToB"}
            ])
        );
        // DAO recorded the same source table and field at each ordinal.
        assert_eq!(
            queries[2]["columns"],
            serde_json::json!([
                {"table":"t0003","field":"CId"}, {"table":"t0001","field":"AId"}
            ])
        );
        assert_eq!(
            queries[3]["columns"],
            serde_json::json!([
                {"table":"t0001","field":"AId"}, {"table":"t0002","field":"BId"},
                {"table":"t0003","field":"CId"}, {"table":"t0005","field":"EId"}
            ])
        );
        assert_eq!(
            queries[4]["columns"],
            serde_json::json!([
                {"table":"t0004","field":"DId"}, {"table":"t0004","field":"DKey"},
                {"table":"t0004","field":"Alt"}, {"table":"t0004","field":"Mark"},
                {"table":"t0003","field":"Mark","alias":"ChosenMark"},
                {"table":"t0002","field":"Caption","alias":"Card"},
                {"table":"t0005","field":"EKey","alias":"SideKey"}
            ])
        );
        assert_eq!(queries[3]["orderBy"][0]["table"], "t0003");
        assert_eq!(queries[3]["orderBy"][0]["field"], "CId");
        assert_eq!(queries[4]["savedOrderBy"][0]["alias"], "ChosenMark");
        assert_eq!(queries[4]["savedOrderBy"][0]["field"], "Mark");
        assert_eq!(queries[4]["expandedColumns"], 4);
        assert_eq!(queries[4]["readsCalculatedField"], true);
        assert_eq!(
            queries[5]["columns"],
            serde_json::json!([
                {"table":"t0003","field":"Mark","alias":"EmptyBanner"}
            ])
        );
        assert_eq!(
            fs::read_to_string(project.join("Views/q0002.sql")).unwrap(),
            "CREATE VIEW [rfm_query].[QA02_ChainLeft] AS\n\
             SELECT s.[AId] AS [AId], r.[BId] AS [BId], t.[CId] AS [CId], s.[ToB] AS [Alt], s.[Alt] AS [ToB] FROM [dbo].[Atlas] AS s INNER JOIN [dbo].[Birch] AS r ON s.[ToB] = r.[BKey] INNER JOIN [dbo].[Cedar] AS t ON r.[ToC] = t.[CKey];\n"
        );
        assert_eq!(
            fs::read_to_string(project.join("Check/q0002.sql")).unwrap(),
            concat!(
                "CREATE VIEW [rfm_check].[q0002] AS\n",
                "SELECT ROW_NUMBER() OVER (ORDER BY [h]) AS [n], [h]\n",
                "FROM (\n    SELECT LOWER(CONVERT(char(64), HASHBYTES('SHA2_256',\n",
                "        CONVERT(varbinary(max), 0x)\n",
                "        + CASE WHEN [AId] IS NULL THEN 0x00 ELSE 0x02 + CONVERT(binary(8), CONVERT(bigint, DATALENGTH(CONVERT(nvarchar(20), [AId])))) + CONVERT(varbinary(max), CONVERT(nvarchar(20), [AId])) END\n",
                "        + CASE WHEN [BId] IS NULL THEN 0x00 ELSE 0x02 + CONVERT(binary(8), CONVERT(bigint, DATALENGTH(CONVERT(nvarchar(20), [BId])))) + CONVERT(varbinary(max), CONVERT(nvarchar(20), [BId])) END\n",
                "        + CASE WHEN [CId] IS NULL THEN 0x00 ELSE 0x02 + CONVERT(binary(8), CONVERT(bigint, DATALENGTH(CONVERT(nvarchar(20), [CId])))) + CONVERT(varbinary(max), CONVERT(nvarchar(20), [CId])) END\n",
                "        + CASE WHEN [Alt] IS NULL THEN 0x00 ELSE 0x02 + CONVERT(binary(8), CONVERT(bigint, DATALENGTH(CONVERT(nvarchar(20), [Alt])))) + CONVERT(varbinary(max), CONVERT(nvarchar(20), [Alt])) END\n",
                "        + CASE WHEN [ToB] IS NULL THEN 0x00 ELSE 0x02 + CONVERT(binary(8), CONVERT(bigint, DATALENGTH(CONVERT(nvarchar(20), [ToB])))) + CONVERT(varbinary(max), CONVERT(nvarchar(20), [ToB])) END), 2)) AS [h]\n",
                "    FROM [rfm_query].[QA02_ChainLeft]\n) AS [x];\n"
            )
        );
    }

    #[test]
    fn recorded_tree_views_and_hash_views_match_hand_pinned_sql() {
        let source = bundle("query-join-tree");
        let out = Fixture::new("sentinel", b"");
        let project = out.dir().join("project");
        assert!(write_project(source.dir(), &project).unwrap().published);
        for (id, view, hash_view) in [
            (
                "q0003",
                "CREATE VIEW [rfm_query].[QA03_ChainRight] AS\n\
                 SELECT t.[CId] AS [CId], s.[AId] AS [AId] FROM [dbo].[Atlas] AS s INNER JOIN [dbo].[Birch] AS r ON s.[ToB] = r.[BKey] INNER JOIN [dbo].[Cedar] AS t ON r.[ToC] = t.[CKey];\n",
                "CREATE VIEW [rfm_check].[q0003] AS
SELECT ROW_NUMBER() OVER (ORDER BY [h]) AS [n], [h]
FROM (
    SELECT LOWER(CONVERT(char(64), HASHBYTES('SHA2_256',
        CONVERT(varbinary(max), 0x)
        + CASE WHEN [CId] IS NULL THEN 0x00 ELSE 0x02 + CONVERT(binary(8), CONVERT(bigint, DATALENGTH(CONVERT(nvarchar(20), [CId])))) + CONVERT(varbinary(max), CONVERT(nvarchar(20), [CId])) END
        + CASE WHEN [AId] IS NULL THEN 0x00 ELSE 0x02 + CONVERT(binary(8), CONVERT(bigint, DATALENGTH(CONVERT(nvarchar(20), [AId])))) + CONVERT(varbinary(max), CONVERT(nvarchar(20), [AId])) END), 2)) AS [h]
    FROM [rfm_query].[QA03_ChainRight]
) AS [x];\n",
            ),
            (
                "q0004",
                "CREATE VIEW [rfm_query].[QA04_Hub] AS\n\
                 SELECT s.[AId] AS [AId], r.[BId] AS [BId], t.[CId] AS [CId], u.[EId] AS [EId] FROM [dbo].[Atlas] AS s INNER JOIN [dbo].[Birch] AS r ON s.[ToB] = r.[BKey] INNER JOIN [dbo].[Cedar] AS t ON r.[ToC] = t.[CKey] INNER JOIN [dbo].[Elm] AS u ON r.[ToE] = u.[EKey];\n",
                "CREATE VIEW [rfm_check].[q0004] AS
SELECT ROW_NUMBER() OVER (ORDER BY [h]) AS [n], [h]
FROM (
    SELECT LOWER(CONVERT(char(64), HASHBYTES('SHA2_256',
        CONVERT(varbinary(max), 0x)
        + CASE WHEN [AId] IS NULL THEN 0x00 ELSE 0x02 + CONVERT(binary(8), CONVERT(bigint, DATALENGTH(CONVERT(nvarchar(20), [AId])))) + CONVERT(varbinary(max), CONVERT(nvarchar(20), [AId])) END
        + CASE WHEN [BId] IS NULL THEN 0x00 ELSE 0x02 + CONVERT(binary(8), CONVERT(bigint, DATALENGTH(CONVERT(nvarchar(20), [BId])))) + CONVERT(varbinary(max), CONVERT(nvarchar(20), [BId])) END
        + CASE WHEN [CId] IS NULL THEN 0x00 ELSE 0x02 + CONVERT(binary(8), CONVERT(bigint, DATALENGTH(CONVERT(nvarchar(20), [CId])))) + CONVERT(varbinary(max), CONVERT(nvarchar(20), [CId])) END
        + CASE WHEN [EId] IS NULL THEN 0x00 ELSE 0x02 + CONVERT(binary(8), CONVERT(bigint, DATALENGTH(CONVERT(nvarchar(20), [EId])))) + CONVERT(varbinary(max), CONVERT(nvarchar(20), [EId])) END), 2)) AS [h]
    FROM [rfm_query].[QA04_Hub]
) AS [x];\n",
            ),
            (
                "q0005",
                "CREATE VIEW [rfm_query].[QA05_Fork] AS\n\
                 SELECT u.[DId] AS [DId], u.[DKey] AS [DKey], u.[Alt] AS [Alt], u.[Mark] AS [Mark], t.[Mark] AS [ChosenMark], r.[Caption] AS [Card], v.[EKey] AS [SideKey] FROM [dbo].[Atlas] AS s INNER JOIN [dbo].[Birch] AS r ON s.[ToB] = r.[BKey] INNER JOIN [dbo].[Cedar] AS t ON r.[ToC] = t.[CKey] INNER JOIN [dbo].[Delta] AS u ON t.[ToD] = u.[DKey] INNER JOIN [dbo].[Elm] AS v ON r.[ToE] = v.[EKey];\n",
                "CREATE VIEW [rfm_check].[q0005] AS
SELECT ROW_NUMBER() OVER (ORDER BY [h]) AS [n], [h]
FROM (
    SELECT LOWER(CONVERT(char(64), HASHBYTES('SHA2_256',
        CONVERT(varbinary(max), 0x)
        + CASE WHEN [DId] IS NULL THEN 0x00 ELSE 0x02 + CONVERT(binary(8), CONVERT(bigint, DATALENGTH(CONVERT(nvarchar(20), [DId])))) + CONVERT(varbinary(max), CONVERT(nvarchar(20), [DId])) END
        + CASE WHEN [DKey] IS NULL THEN 0x00 ELSE 0x02 + CONVERT(binary(8), CONVERT(bigint, DATALENGTH(CONVERT(nvarchar(20), [DKey])))) + CONVERT(varbinary(max), CONVERT(nvarchar(20), [DKey])) END
        + CASE WHEN [Alt] IS NULL THEN 0x00 ELSE 0x02 + CONVERT(binary(8), CONVERT(bigint, DATALENGTH(CONVERT(nvarchar(20), [Alt])))) + CONVERT(varbinary(max), CONVERT(nvarchar(20), [Alt])) END
        + CASE WHEN [Mark] IS NULL THEN 0x00 ELSE 0x02 + CONVERT(binary(8), CONVERT(bigint, DATALENGTH([Mark]))) + CONVERT(varbinary(max), [Mark]) END
        + CASE WHEN [ChosenMark] IS NULL THEN 0x00 ELSE 0x02 + CONVERT(binary(8), CONVERT(bigint, DATALENGTH([ChosenMark]))) + CONVERT(varbinary(max), [ChosenMark]) END
        + CASE WHEN [Card] IS NULL THEN 0x00 ELSE 0x02 + CONVERT(binary(8), CONVERT(bigint, DATALENGTH([Card]))) + CONVERT(varbinary(max), [Card]) END
        + CASE WHEN [SideKey] IS NULL THEN 0x00 ELSE 0x02 + CONVERT(binary(8), CONVERT(bigint, DATALENGTH(CONVERT(nvarchar(20), [SideKey])))) + CONVERT(varbinary(max), CONVERT(nvarchar(20), [SideKey])) END), 2)) AS [h]
    FROM [rfm_query].[QA05_Fork]
) AS [x];\n",
            ),
            (
                "q0006",
                "CREATE VIEW [rfm_query].[QA06_Empty] AS\n\
                 SELECT t.[Mark] AS [EmptyBanner] FROM [dbo].[Atlas] AS s INNER JOIN [dbo].[Cedar] AS t ON s.[ToB] = t.[ToD] INNER JOIN [dbo].[Birch] AS r ON t.[CKey] = r.[ToC];\n",
                "CREATE VIEW [rfm_check].[q0006] AS
SELECT ROW_NUMBER() OVER (ORDER BY [h]) AS [n], [h]
FROM (
    SELECT LOWER(CONVERT(char(64), HASHBYTES('SHA2_256',
        CONVERT(varbinary(max), 0x)
        + CASE WHEN [EmptyBanner] IS NULL THEN 0x00 ELSE 0x02 + CONVERT(binary(8), CONVERT(bigint, DATALENGTH([EmptyBanner]))) + CONVERT(varbinary(max), [EmptyBanner]) END), 2)) AS [h]
    FROM [rfm_query].[QA06_Empty]
) AS [x];\n",
            ),
        ] {
            assert_eq!(fs::read_to_string(project.join(format!("Views/{id}.sql"))).unwrap(), view, "{id}");
            assert_eq!(fs::read_to_string(project.join(format!("Check/{id}.sql"))).unwrap(), hash_view, "{id}");
        }
    }

    #[test]
    fn staged_join_tree_faults_withhold_even_the_legacy_control() {
        let source = bundle("query-join-tree");
        let out = Fixture::new("sentinel", b"");
        for (label, file, old, bad) in [
            (
                "later-edge",
                "Views/q0002.sql",
                "r.[ToC] = t.[CKey]",
                "s.[ToB] = t.[CKey]",
            ),
            (
                "slot",
                "Views/q0002.sql",
                "s.[ToB] AS [Alt]",
                "s.[Alt] AS [Alt]",
            ),
            (
                "hash-label",
                "Check/q0002.sql",
                "CASE WHEN [Alt]",
                "CASE WHEN [ToB]",
            ),
            (
                "table-width",
                "Tables/t0003.sql",
                "nvarchar(40)",
                "nvarchar(41)",
            ),
            (
                "table-order",
                "Views/q0002.sql",
                "[dbo].[Cedar] AS t",
                "[dbo].[Delta] AS t",
            ),
            (
                "schema",
                "Views/q0002.sql",
                "[dbo].[Cedar]",
                "[other].[Cedar]",
            ),
            (
                "kind",
                "Views/q0002.sql",
                "INNER JOIN [dbo].[Cedar]",
                "LEFT JOIN [dbo].[Cedar]",
            ),
            (
                "predicate",
                "Views/q0002.sql",
                " = t.[CKey]",
                " <> t.[CKey]",
            ),
            ("right-edge", "Views/q0002.sql", " = t.[CKey]", " = t.[ToD]"),
            (
                "early-alias",
                "Views/q0002.sql",
                " AS r ON s.[ToB]",
                " AS r ON t.[ToB]",
            ),
            ("duplicate-alias", "Views/q0002.sql", " AS t ON", " AS r ON"),
            (
                "label-order",
                "Views/q0002.sql",
                "AS [Alt], s.[Alt] AS [ToB]",
                "AS [ToB], s.[Alt] AS [Alt]",
            ),
            (
                "slot-source",
                "Views/q0005.sql",
                "t.[Mark] AS [ChosenMark]",
                "r.[Mark] AS [ChosenMark]",
            ),
            ("column-count", "Views/q0002.sql", ", s.[Alt] AS [ToB]", ""),
            (
                "join-count",
                "Views/q0006.sql",
                " INNER JOIN [dbo].[Birch] AS r ON t.[CKey] = r.[ToC]",
                "",
            ),
            (
                "alias-spelling",
                "Views/q0006.sql",
                " AS r ON t.[CKey] = r.[ToC]",
                " AS u ON t.[CKey] = u.[ToC]",
            ),
            ("terminator", "Views/q0002.sql", ";\n", ";\n-- extra\n"),
        ] {
            let project = out.dir().join(label);
            let report = write_project_with(source.dir(), &project, |boundary, staged| {
                if boundary == ReadBoundary::Queries {
                    let path = staged.join(file);
                    let text = fs::read_to_string(&path).unwrap();
                    assert_eq!(text.matches(old).count(), 1, "{label}");
                    fs::write(path, text.replacen(old, bad, 1)).unwrap();
                }
            })
            .unwrap();
            assert!(report.published && report.query_proof_failed(), "{label}");
            assert!(
                !project.join("Views").exists() && project.join(SCRIPT).exists(),
                "{label}"
            );
            let queries = serde_json::to_value(&report.queries).unwrap();
            let affected = match label {
                "slot-source" => 4,
                "join-count" | "alias-spelling" => 5,
                _ => 1,
            };
            assert_eq!(queries[affected]["state"], "refused");
            assert_eq!(queries[6]["state"], "refused");
            assert!(queries[affected].get("columns").is_none());
            if label != "table-width" {
                assert_eq!(
                    report.queries[affected].reasons.last().unwrap().cause,
                    "queryProof",
                    "{label}"
                );
            }
            assert!(queries[6].get("proof").is_none());
        }
    }

    #[test]
    fn join_tree_withholds_all_views_for_a_wrong_dao_count_or_bag() {
        let out = Fixture::new("sentinel", b"");
        for fault in ["missing", "extra", "wrong-slot"] {
            let source = bundle("query-join-tree");
            let mut oracle = open(source.dir()).unwrap().oracle;
            let result = oracle.queries[1].result.as_mut().unwrap();
            let path = source.dir().join("oracle").join(&result.file);
            let data = fs::read_to_string(&path).unwrap();
            let first = data.lines().next().unwrap();
            let mut fields: Vec<_> = first.split('\t').collect();
            assert_ne!(fields[3], fields[4]);
            fields.swap(3, 4);
            let changed = match fault {
                "missing" => data.split_once('\n').unwrap().1.to_owned(),
                "extra" => format!("{first}\n{data}"),
                _ => data.replacen(first, &fields.join("\t"), 1),
            };
            result.count = changed.lines().count() as u64;
            result.sha256 = Sha256Digest::of(changed.as_bytes());
            fs::write(path, changed).unwrap();
            fs::write(
                source.dir().join("oracle/oracle.json"),
                serde_json::to_string_pretty(&oracle).unwrap() + "\n",
            )
            .unwrap();
            let project = out.dir().join(fault);
            let report = write_project(source.dir(), &project).unwrap();
            assert!(report.published && report.query_proof_failed(), "{fault}");
            assert!(
                !project.join("Views").exists() && project.join(SCRIPT).exists(),
                "{fault}"
            );
            assert_eq!(
                report.queries[1].reasons.last().unwrap().cause,
                "queryProof"
            );
            assert_eq!(
                report.queries[6].reasons.last().unwrap().cause,
                "withheldAfterQueryProof"
            );
        }
    }

    #[test]
    fn a_third_cached_table_must_match_its_count_even_with_the_same_join_rows() {
        let source = bundle("query-join-tree");
        let mut oracle = open(source.dir()).unwrap().oracle;
        for table in &mut oracle.tables[..3] {
            table.rows.as_mut().unwrap().count = 1;
        }
        let plans = plan::plan(&oracle);
        let sources: Vec<_> = oracle.tables[..3].iter().map(|t| &plans[&t.id]).collect();
        let join = query::Join {
            tables: sources.iter().map(|p| p.table.id).collect(),
            edges: vec![[(0, 1), (1, 1)], [(1, 2), (2, 1)]],
            slots: vec![(0, 0), (2, 0)],
            reservation: None,
        };
        let key = Cell::Text(vec![u16::from(b'1')]);
        let atlas = [vec![key.clone(); 4]];
        let birch = [vec![key.clone(); 5]];
        let cedar = [vec![key; 4], vec![Cell::Null; 4]];
        for (cached, matches, read) in [(&cedar[..1], true, 1), (&cedar[..], false, 0)] {
            let mut rows = 0;
            assert_eq!(
                evaluate(&join, &sources, &[&atlas, &birch, cached], 1, |_| {
                    rows += 1;
                    Ok(())
                })
                .unwrap(),
                matches
            );
            assert_eq!(rows, read);
        }
    }

    #[test]
    fn evaluator_rejects_an_excess_before_projecting_its_range() {
        let source = bundle("query-join-tree");
        let mut oracle = open(source.dir()).unwrap().oracle;
        oracle.tables[0].rows.as_mut().unwrap().count = 64;
        oracle.tables[1].rows.as_mut().unwrap().count = 64;
        let plans = plan::plan(&oracle);
        let pair = [&plans[&oracle.tables[0].id], &plans[&oracle.tables[1].id]];
        let join = query::Join {
            tables: pair.iter().map(|p| p.table.id).collect(),
            edges: vec![[(0, 1), (1, 1)]],
            slots: vec![(0, 3); 14],
            reservation: None,
        };
        let key = Cell::Text(vec![u16::from(b'1')]);
        let mut a = vec![Cell::Null; 4];
        let mut b = vec![Cell::Null; 6];
        a[1] = key.clone();
        b[1] = key;
        let (a, b) = (vec![a; 64], vec![b; 64]);
        assert!(evaluate(&join, &pair, &[&a, &b], 4096, |_| Ok(())).unwrap());
        let mut seen = 0;
        assert!(
            !evaluate(&join, &pair, &[&a, &b], 1, |_| {
                seen += 1;
                Ok(())
            })
            .unwrap()
        );
        assert_eq!(seen, 0, "an oversized equal range projects no rows");
        assert!(!evaluate(&join, &pair, &[&a, &b], 4097, |_| Ok(())).unwrap());
    }

    #[test]
    fn an_expanded_join_passes_project_proof() {
        let source = bundle("synthetic4");
        let mut oracle = open(source.dir()).unwrap().oracle;
        let root = source.dir().join("oracle");
        let crate_rows: String = (1..=64).map(|id| format!("{id}\tX\t1\t0\n")).collect();
        let parcel_rows: String = (1..=64).map(|id| format!("{id}\t1\t\\N\n")).collect();
        for (table, data) in oracle.tables.iter_mut().zip([crate_rows, parcel_rows]) {
            let rows = table.rows.as_mut().unwrap();
            let mut bag: Vec<_> = data
                .lines()
                .map(|line| {
                    let cells: Vec<_> = line
                        .split('\t')
                        .map(|value| {
                            if value == "\\N" {
                                Cell::Null
                            } else {
                                Cell::Text(value.encode_utf16().collect())
                            }
                        })
                        .collect();
                    (hash_row(&cells), line)
                })
                .collect();
            bag.sort_unstable();
            let (mut hashes, mut data) = (String::new(), String::new());
            for (hash, line) in bag {
                writeln!(hashes, "{hash}").unwrap();
                writeln!(data, "{line}").unwrap();
            }
            rows.count = 64;
            rows.sha256 = Sha256Digest::of(data.as_bytes());
            rows.hashes_sha256 = Sha256Digest::of(hashes.as_bytes());
            fs::write(root.join(&rows.file), data).unwrap();
            fs::write(root.join(&rows.file).with_extension("hashes"), hashes).unwrap();
        }
        let control = "SELECT ParcelId FROM Parcel";
        let projection = (0..14)
            .map(|n| format!("Parcel.Remark AS C{n}"))
            .collect::<Vec<_>>()
            .join(", ");
        let join = format!(
            "SELECT {projection} FROM Parcel INNER JOIN Crate ON Parcel.CrateId=Crate.Kind"
        );
        let package = fixture("synthetic4")
            .replace_file(
                "template/database/objects/queryCrateLabels.txt",
                format!("dbMemo \"SQL\" =\"{control}\"\r\n").into_bytes(),
            )
            .replace_file(
                "template/database/objects/queryParcelsPerCrate.txt",
                format!("dbMemo \"SQL\" =\"{join}\"\r\n").into_bytes(),
            )
            .build();
        oracle.package.bytes = package.len() as u64;
        oracle.package.sha256 = Sha256Digest::of(&package);
        fs::write(source.dir().join("package.accdt"), package).unwrap();
        let results = [
            (
                control,
                (1..=64).map(|id| format!("{id}\n")).collect::<String>(),
                vec![("ParcelId".into(), 4, ValueType::LongInteger)],
            ),
            (
                &join,
                (vec!["\\N"; 14].join("\t") + "\n").repeat(4096),
                (0..14)
                    .map(|n| (format!("C{n}"), 10, ValueType::Text))
                    .collect(),
            ),
        ];
        for (query, (sql, data, columns)) in oracle.queries.iter_mut().zip(results) {
            query.sql = sql.into();
            let result = query.result.as_mut().unwrap();
            result.columns = columns
                .into_iter()
                .map(|(name, type_code, value_type)| Column {
                    name,
                    type_code,
                    value_type,
                    scale: None,
                })
                .collect();
            result.count = data.lines().count() as u64;
            result.sha256 = Sha256Digest::of(data.as_bytes());
            fs::write(root.join(&result.file), data).unwrap();
        }
        fs::write(
            root.join("oracle.json"),
            serde_json::to_string_pretty(&oracle).unwrap() + "\n",
        )
        .unwrap();
        let out = Fixture::new("sentinel", b"");
        let report = write_project(source.dir(), out.dir().join("project")).unwrap();
        assert_eq!(
            (report.queries[1].state, report.queries[1].rows),
            ("offlineMatched", 4096),
            "{report:?}"
        );
        assert_eq!(
            (report.queries[0].state, report.queries[0].rows),
            ("offlineMatched", 64)
        );
    }

    #[test]
    fn query_proof_keeps_multiplicity_null_empty_unicode_and_dates() {
        let source = bundle("synthetic1");
        let mut oracle = open(source.dir()).unwrap().oracle;
        let root = source.dir().join("oracle");
        let sql = "SELECT [Title], [Added] FROM [Item]";
        let xml = include_str!("../../../../testkit/fixtures/access/synthetic1/template/database/objects/tableItem.xsd")
            .replace("name=\"Title\" minOccurs=\"1\" od:jetType=\"text\" od:sqlSType=\"nvarchar\" od:nonNullable=\"yes\"",
                     "name=\"Title\" minOccurs=\"0\" od:jetType=\"text\" od:sqlSType=\"nvarchar\"");
        let part = format!("dbMemo \"SQL\" =\"{sql}\"\r\n");
        let package = fixture("synthetic1")
            .replace_file("template/database/objects/tableItem.xsd", xml)
            .replace_file(
                "template/database/objects/queryItemsOver.txt",
                part.as_bytes(),
            )
            .replace_file(
                "template/database/objects/queryItemsPerShelf.txt",
                part.as_bytes(),
            )
            .build();
        oracle.package.bytes = package.len() as u64;
        oracle.package.sha256 = Sha256Digest::of(&package);
        fs::write(source.dir().join("package.accdt"), package).unwrap();
        let date = "2030-01-02T03:04:05.123";
        let text = |s: &str| Cell::Text(s.encode_utf16().collect());
        let mut table_rows = Vec::new();
        for (id, name) in [("1", None), ("2", None), ("3", Some("é🎵"))] {
            let row = format!(
                "{id}\t1\t{}\t0.0000\t\\N\t{date}\t0\n",
                name.unwrap_or(r"\N")
            );
            let cells = [
                text(id),
                text("1"),
                name.map_or(Cell::Null, text),
                text("0.0000"),
                Cell::Null,
                text(date),
                text("0"),
            ];
            table_rows.push((hash_row(&cells), row));
        }
        table_rows.sort();
        let (hashes, rows) = table_rows.into_iter().fold(
            (String::new(), String::new()),
            |(mut hashes, mut rows), (hash, row)| {
                writeln!(hashes, "{hash}").unwrap();
                rows.push_str(&row);
                (hashes, rows)
            },
        );
        let table = &mut oracle.tables[0];
        table.fields[2].required = false;
        table.fields[2].allow_zero_length = true;
        let index = table.rows.as_mut().unwrap();
        index.sha256 = Sha256Digest::of(rows.as_bytes());
        index.hashes_sha256 = Sha256Digest::of(hashes.as_bytes());
        let path = root.join(&index.file);
        fs::write(&path, rows).unwrap();
        fs::write(path.with_extension("hashes"), hashes).unwrap();

        let columns = [
            ("Title", 10, ValueType::Text),
            ("Added", 8, ValueType::DateTime),
        ]
        .map(|(name, type_code, value_type)| Column {
            name: name.into(),
            type_code,
            value_type,
            scale: None,
        });
        let parameterized = oracle.queries[1].id;
        oracle.findings.retain(|f| {
            !matches!(f.detail,
            FindingDetail::QueryNotRun { query, .. } if query == parameterized)
        });
        for query in &mut oracle.queries[1..] {
            query.sql = sql.into();
            query.parameters = Some(Vec::new());
            query.result = Some(QueryResult {
                columns: columns.to_vec(),
                count: 3,
                file: format!("queries/{}.rows", query.id),
                sha256: Sha256Digest::of(b""),
            });
        }
        let a = r"\N";
        let b = "é🎵";
        let output = Fixture::new("sentinel", b"");
        let mut baseline = None;
        for (case, expected) in [
            ("equal", [a, a, b]),
            ("multiplicity", [a, b, b]),
            ("null-and-empty", [a, "", b]),
            ("unicode-unit", [a, a, "è🎵"]),
        ] {
            for (query, values) in oracle.queries[1..].iter_mut().zip([expected, [a, a, b]]) {
                let result = query.result.as_mut().unwrap();
                let rows = values.map(|name| format!("{name}\t{date}\n")).concat();
                result.sha256 = Sha256Digest::of(rows.as_bytes());
                fs::write(root.join(&result.file), rows).unwrap();
            }
            fs::write(
                root.join("oracle.json"),
                serde_json::to_string_pretty(&oracle).unwrap() + "\n",
            )
            .unwrap();
            let project = output.dir().join(case);
            let report = write_project(source.dir(), &project).unwrap();
            assert!(report.published, "{case}");
            if case == "equal" {
                assert!(
                    report.queries[1..]
                        .iter()
                        .all(|q| q.state == "offlineMatched" && q.rows == 3)
                );
                baseline = Some(project);
            } else {
                assert_eq!(report.queries[1].reasons[0].cause, "queryProof", "{case}");
                assert_eq!(
                    report.queries[2].reasons[0].cause, "withheldAfterQueryProof",
                    "{case}"
                );
                assert!(
                    !project.join("Views").exists() && !project.join("Check/q0003.sql").exists()
                );
                for file in [SCRIPT, "Tables/t0001.sql", "Check/t0001.sql"] {
                    assert_eq!(
                        fs::read(project.join(file)).unwrap(),
                        fs::read(baseline.as_ref().unwrap().join(file)).unwrap()
                    );
                }
            }
        }
    }

    #[test]
    fn proof_enforces_exact_join_bag_reservation() {
        let source = bundle("query-join-tree");
        let inspected = inspect(source.dir()).unwrap();
        let oracle = &inspected.bundle.oracle;
        let plans = plan::plan(oracle);
        let output = Fixture::new("sentinel", b"");
        let report = write_project_with(
            source.dir(),
            &output.dir().join("project"),
            |boundary, staged| {
                if boundary != ReadBoundary::Queries {
                    return;
                }
                let budget = bundle_budget(source.dir());
                let (mut views, _) =
                    query::admit_at(&inspected.bundle, &plans, &budget, staged.parent().unwrap());
                let id = *views
                    .iter()
                    .find(|(_, v)| {
                        v.join.is_some() && v.query.result.as_ref().is_some_and(|q| q.count > 0)
                    })
                    .unwrap()
                    .0;
                let distinct = query_hashes(source.dir(), &[id]).unwrap().len() as u64;
                let exact = bag_bytes(distinct) / 2;
                let check = |views: &BTreeMap<QueryId, View<'_>>| {
                    prove(
                        source.dir(),
                        staged,
                        oracle,
                        views,
                        &plans,
                        &BTreeMap::new(),
                        &bundle_budget(source.dir()),
                    )
                };
                assert_eq!(
                    views[&id]
                        .join
                        .as_ref()
                        .unwrap()
                        .reservation
                        .as_ref()
                        .unwrap()
                        .bag_bytes,
                    3168,
                    "both sides of nine rows"
                );
                for limit in [exact, exact - 1] {
                    views
                        .get_mut(&id)
                        .unwrap()
                        .join
                        .as_mut()
                        .unwrap()
                        .reservation
                        .as_mut()
                        .unwrap()
                        .bag_bytes = limit;
                    let result = check(&views);
                    if limit == exact {
                        assert!(
                            result.as_ref().is_ok_and(BTreeSet::is_empty),
                            "exact bag reservation must pass proof: {result:?}"
                        );
                    } else {
                        assert!(
                            matches!(
                                result,
                                Err(Error::Bundle(BundleError::Budget(
                                    rfm_bounded::budget::Spent::Bytes { limit: found }
                                ))) if found == limit
                            ),
                            "one byte below the exact bag reservation must refuse: {result:?}"
                        );
                    }
                }
                let reservation = views
                    .get_mut(&id)
                    .unwrap()
                    .join
                    .as_mut()
                    .unwrap()
                    .reservation
                    .as_mut()
                    .unwrap();
                reservation.bag_bytes = exact;
                reservation.eval.steps -= 1;
                let limit = reservation.eval.steps;
                let result = check(&views);
                assert!(
                    matches!(
                        result,
                        Err(Error::Bundle(BundleError::Budget(
                            rfm_bounded::budget::Spent::Steps { limit: found }
                        ))) if found == limit
                    ),
                    "one step below the exact evaluation reservation must refuse: {result:?}"
                );
            },
        )
        .unwrap();
        assert!(report.published && !report.query_proof_failed());
    }

    #[test]
    fn query_proof_reserves_the_column_union_without_unused_text() {
        let source = bundle("query-join-tree");
        let inspected = inspect(source.dir()).unwrap();
        let oracle = &inspected.bundle.oracle;
        let plans = plan::plan(oracle);
        let output = Fixture::new("sentinel", b"");
        let report = write_project_with(
            source.dir(),
            &output.dir().join("project"),
            |boundary, staged| {
                if boundary != ReadBoundary::Queries {
                    return;
                }
                let budget = bundle_budget(source.dir());
                let admit = || {
                    query::admit_at(&inspected.bundle, &plans, &budget, staged.parent().unwrap()).0
                };
                let views = admit();
                let check = |views| {
                    prove(
                        source.dir(),
                        staged,
                        oracle,
                        views,
                        &plans,
                        &BTreeMap::new(),
                        &bundle_budget(source.dir()),
                    )
                };
                assert!(check(&views).unwrap().is_empty());

                let mut short = admit();
                let mut distinct = ColumnCharges::new();
                let mut shared = None;
                for column in short
                    .values()
                    .filter_map(|view| view.join.as_ref())
                    .flat_map(|join| &join.reservation.as_ref().unwrap().columns)
                {
                    if distinct.insert(*column.0, *column.1).is_some() {
                        shared = Some(*column.0);
                    }
                }
                let shared = shared.expect("two joins sharing a projected column");
                let limit = distinct.values().sum::<u64>() - 1;
                for join in short.values_mut().filter_map(|view| view.join.as_mut()) {
                    if let Some(bytes) = join.reservation.as_mut().unwrap().columns.get_mut(&shared)
                    {
                        *bytes -= 1;
                    }
                }
                let result = check(&short);
                assert!(
                    matches!(
                        result,
                        Err(Error::Bundle(BundleError::Budget(
                            rfm_bounded::budget::Spent::Bytes { limit: found }
                        ))) if found == limit
                    ),
                    "one byte below the distinct column union must refuse: {result:?}"
                );

                // This unused field used to exhaust the old whole-row cache limit.
                let script = staged.join(SCRIPT);
                let original = fs::read_to_string(&script).unwrap();
                let wide = "x".repeat(1_700_000);
                let mut changed = String::new();
                let mut widened = 0;
                for line in original.lines() {
                    if line.starts_with("    INSERT INTO [dbo].[Atlas] ") {
                        let (keys, _) = line.rsplit_once(", ").unwrap();
                        writeln!(changed, "{keys}, N'{wide}');").unwrap();
                        widened += 1;
                    } else {
                        writeln!(changed, "{line}").unwrap();
                    }
                }
                assert_eq!(widened, 5);
                fs::write(&script, changed).unwrap();
                let result = check(&views);
                fs::write(script, original).unwrap();
                assert!(
                    result.as_ref().is_ok_and(BTreeSet::is_empty),
                    "unused wide values do not spend the proof reservation: {result:?}"
                );
            },
        )
        .unwrap();
        assert!(report.published && !report.query_proof_failed());
    }

    #[test]
    fn query_proof_observes_changed_sql_cell_and_propagates_spent_budget() {
        let source = bundle("synthetic3");
        let output = Fixture::new("sentinel", b"");
        let project = output.dir().join("project");
        assert!(write_project(source.dir(), &project).unwrap().published);
        let inspected = inspect(source.dir()).unwrap();
        let oracle = &inspected.bundle.oracle;
        let plans = plan::plan(oracle);
        let budget = bundle_budget(source.dir());
        let (views, _) = query::admit(&inspected.bundle, &plans, &budget);
        assert_eq!(views.len(), 2);
        let children = BTreeMap::new();
        let check = |budget| {
            prove(
                source.dir(),
                &project,
                oracle,
                &views,
                &plans,
                &children,
                budget,
            )
        };
        assert!(check(&budget).unwrap().is_empty());

        let expected_budget = ReadBudget::new(4096, 1000);
        let mut bag = QueryBags::default();
        expected(
            source.dir(),
            |_| true,
            |id, row| bag.add(id, row, Side::Expected, &expected_budget),
        )
        .unwrap();
        let used = expected_budget.used();
        let small = ReadBudget::new(used.bytes, used.steps + 1);
        let error = check(&small).unwrap_err();
        assert!(matches!(error, Error::Bundle(BundleError::Budget(_))));
        assert_eq!(failure_cause(&error), "queryProofLimit");

        let script = project.join(SCRIPT);
        let text = fs::read_to_string(&script).unwrap();
        assert!(text.contains("1.5000"));
        fs::write(script, text.replacen("1.5000", "7.5000", 1)).unwrap();
        let failed = check(&budget).unwrap();
        assert_eq!(failed, BTreeSet::from([oracle.queries[0].id]));
    }

    #[test]
    fn query_proof_classifies_overflow_and_unreadable_script() {
        assert_eq!(
            failure_cause(&Error::OccurrenceOverflow),
            "queryProofOverflow"
        );
        assert_eq!(
            failure_cause(&Error::Script { line: 42 }),
            "queryProofUnreadable"
        );
    }
}
