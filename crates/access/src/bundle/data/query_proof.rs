use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::io::{self, Read as _};
use std::path::Path;

use super::super::{
    Cell, Error as BundleError, Limits, Oracle, QueryId, ReadBudget, RowSource, Sha256Digest,
    TableId, bundle_budget, rows::hash_cells, visit_payload,
};
use super::{
    Error, SCRIPT,
    child_sql::Child,
    plan::TablePlan,
    proof::{self, Counts, Side, occurrence},
    query::View,
    read::consume,
    sql::{self, identifier},
};

const SCHEMA: &str = "CREATE SCHEMA [rfm_query];\n";
type Bag = BTreeMap<(QueryId, Sha256Digest), Counts>;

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

fn hash_sql(view: &View<'_>, plan: &TablePlan<'_>) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    sql::hash_view(
        &mut bytes,
        view.query.id,
        "rfm_query",
        &view.query.name,
        view.fields.iter().map(|&i| {
            (
                plan.kinds[i].ok_or(io::ErrorKind::InvalidData),
                plan.table.fields[i].name.as_str(),
            )
        }),
    )?;
    Ok(bytes)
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
        let plan = &plans[&view.table];
        let fields = view
            .fields
            .iter()
            .map(|&i| {
                let col = identifier(&plan.table.fields[i].name);
                format!("s.{col} AS {col}")
            })
            .collect::<Vec<_>>()
            .join(", ");
        let name = format!("{id}.sql");
        fs::write(
            project.join("Views").join(&name),
            format!(
                "CREATE VIEW [rfm_query].{} AS\nSELECT {fields} FROM [dbo].{} AS s;\n",
                identifier(&view.query.name),
                identifier(&plan.table.name),
            ),
        )?;
        fs::write(project.join("Check").join(&name), hash_sql(view, plan)?)?;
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

fn read(path: &Path, max: usize) -> io::Result<Vec<u8>> {
    if !fs::symlink_metadata(path)?.is_file() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut bytes = Vec::new();
    fs::File::open(path)?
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

fn add<'a>(
    bag: &mut Bag,
    id: QueryId,
    cells: impl IntoIterator<Item = &'a Cell>,
    side: Side,
    budget: &ReadBudget,
) -> Result<(), Error> {
    let hash = hash_cells(cells.into_iter().map_while(|cell| {
        let size = match cell {
            Cell::Text(text) => 2 * text.len(),
            Cell::Binary(bytes) => bytes.len(),
            Cell::Null => 0,
        };
        budget.work(9 + size).ok()?;
        Some(cell)
    }));
    budget.check().map_err(super::super::Error::from)?;
    occurrence(bag, (id, hash), side, budget)
}

fn expected(
    bundle: &Path,
    wanted: impl Fn(QueryId) -> bool,
    budget: &ReadBudget,
    bag: &mut Bag,
) -> Result<Oracle, Error> {
    let mut result = Ok(());
    let read = visit_payload(bundle, &Limits::default(), false, |source, row, _| {
        if result.is_ok()
            && let RowSource::Query(q) = source
            && wanted(q.id)
        {
            result = add(bag, q.id, row, Side::Expected, budget);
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
    let mut bag = Bag::new();
    let oracle = expected(
        bundle,
        |id| ids.contains(&id),
        &bundle_budget(bundle),
        &mut bag,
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
    let parents: BTreeSet<_> = views.values().map(|view| view.table).collect();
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
    for (&id, view) in views {
        let plan = &plans[&view.table];
        let filename = format!("{id}.sql");
        let ddl = read(&project.join("Views").join(&filename), 512 * 1024)?;
        let check = hash_sql(view, plan)?;
        let text = std::str::from_utf8(&ddl).map_err(|_| io::Error::from(invalid()))?;
        let fields = observed(text, view, plan);
        let actual_check = read(&project.join("Check").join(&filename), check.len())?;
        if let Some(fields) = fields
            && actual_check == check
        {
            by_table.entry(view.table).or_default().push((id, fields));
        } else {
            failed.insert(id);
        }
    }
    let mut bag = Bag::new();
    if expected(bundle, |id| views.contains_key(&id), budget, &mut bag)? != *oracle {
        return Err(Error::ChangedBundle);
    }
    let active = plans
        .values()
        .filter(|p| p.reasons.is_empty())
        .map(|p| (p.table.name.as_str(), p))
        .collect();
    proof::read_script(
        &project.join(SCRIPT),
        &active,
        children,
        |plan, row| {
            if let Some(list) = by_table.get(&plan.table.id) {
                for (id, fields) in list {
                    add(
                        &mut bag,
                        *id,
                        fields.iter().map(|&i| &row[i]),
                        Side::Actual,
                        budget,
                    )?;
                }
            }
            Ok(())
        },
        |_, _| Ok(()),
    )?;
    failed.extend(
        bag.into_iter()
            .filter_map(|((id, _), n)| (n.expected != n.actual).then_some(id)),
    );
    Ok(failed)
}

#[cfg(test)]
mod tests {
    use super::super::super::{
        Column, FindingDetail, QueryResult, ValueType, inspect, open, rows::hash_row,
    };
    use super::super::{plan, query, write_project};
    use super::*;
    use rfm_testkit::{
        Fixture,
        access::{bundle, fixture},
    };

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
        let mut bag = Bag::new();
        expected(source.dir(), |_| true, &expected_budget, &mut bag).unwrap();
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
