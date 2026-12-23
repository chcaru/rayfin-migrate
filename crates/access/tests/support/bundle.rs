//! Version 1 bundles built in memory, without Access or a database engine.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test helpers may panic"
)]

#[path = "bundle-attachments.rs"]
mod attachments;
#[path = "bundle-witness.rs"]
mod witness;

use std::{
    fs,
    path::{Path, PathBuf},
};

use rfm_access::bundle::{
    Bundle, BundleFile, Cell, CleaningKind, ComplexKind, Error, FindingDetail, InexactInDouble,
    Limits, ObjectId, ObjectKind, Oracle, QueryNotRunReason, ReadFailure, ReadFailureObject,
    RowSource, Sha256Digest, inspect, open, open_with, visit_rows,
};
use rfm_access::codes;
use rfm_access::inventory::SqlSource;
use rfm_ir::Severity;
use rfm_testkit::access::{self, TEMPLATE_XML};
use rfm_testkit::{Fixture, TwbxBuilder};
use serde_json::{Value, json};

use crate as rfm_access;

const ORACLE: &str = "oracle/oracle.json";
const ROWS: &str = "oracle/tables/t0001.rows";
const HASHES: &str = "oracle/tables/t0001.hashes";
const RESULTS: &str = "oracle/queries/q0001.rows";

fn text(units: &[u16]) -> Cell {
    Cell::Text(units.to_vec())
}

#[expect(clippy::disallowed_types, reason = "synthetic hash file bytes")]
fn hashes(row: &[u8], count: usize) -> Vec<u8> {
    format!("{}\n", Sha256Digest::of(row))
        .repeat(count)
        .into_bytes()
}

#[expect(clippy::disallowed_types, reason = "synthetic canonical row bytes")]
fn expected_row_bytes() -> Vec<u8> {
    [
        &[2, 0, 0, 0, 0, 0, 0, 0, 2, 0xff, 0xfe][..],
        &[1, 0, 0, 0, 0, 0, 0, 0, 2, 0xab, 0x00],
        &[0],
        &[2, 0, 0, 0, 0, 0, 0, 0, 0],
        &[2, 0, 0, 0, 0, 0, 0, 0, 4, 0x5c, 0, 0x4e, 0],
        &[
            2, 0, 0, 0, 0, 0, 0, 0, 16, 0x00, 0xd8, 0x00, 0x00, 0x09, 0x00, 0x0a, 0x00, 0x0d, 0x00,
            0x7f, 0x00, 0x3d, 0xd8, 0x00, 0xde,
        ],
    ]
    .concat()
}

fn field(name: &str, code: i32, kind: Option<&str>, in_row: bool) -> Value {
    json!({
        "name": name, "typeCode": code, "type": kind, "size": 0, "required": false,
        "allowZeroLength": false, "autoNumber": false, "precision": null, "scale": null,
        "expression": null, "defaultValue": null, "validationRule": null, "complex": null,
        "inRow": in_row,
    })
}

struct TestBundle {
    fixture: Fixture,
    oracle: Value,
}

impl TestBundle {
    fn new() -> Self {
        let package = TwbxBuilder::new()
            .file("template/template.xml", TEMPLATE_XML)
            .build();
        let fixture = Fixture::new("package.accdt", &package);
        fs::create_dir_all(fixture.dir().join("oracle/tables")).unwrap();
        fs::create_dir(fixture.dir().join("oracle/queries")).unwrap();
        let first = "\\uFEFF\tab00\t\\N\t\t\\\\N\t\\uD800\\u0000\\t\\n\\r\\u007F\u{1f600}\n";
        let rows = first.to_owned() + &first.replacen("\\uFEFF", "\u{feff}", 1);
        let hashes = hashes(&expected_row_bytes(), 2);
        let results = b"second\nfirst\n";
        let mut attachment = field("Photo", 101, None, false);
        attachment["complex"] = json!({"kind": "attachment", "parentRows": 1, "entries": 2});
        #[expect(clippy::disallowed_types, reason = "synthetic manifest arrays")]
        let oracle = json!({
            "format": "rayfin-migrate/access-oracle", "version": 1, "exporter": "1.0.0",
            "engine": {"version": "16.0", "bits": 64},
            "database": {"bytes": 0, "sha256": Sha256Digest::of(b"")},
            "package": {"bytes": package.len(), "sha256": Sha256Digest::of(&package)},
            "tables": [{
                "id": "t0001", "name": "Invented", "hidden": false, "validationRule": null,
                "fields": [
                    field("Leading", 10, Some("text"), true),
                    field("Bytes", 9, Some("binary"), true),
                    field("Nullable", 10, Some("text"), true),
                    attachment,
                    field("Empty", 10, Some("text"), true),
                    field("NotNull", 10, Some("text"), true),
                    field("Units", 12, Some("longText"), true),
                ],
                "indexes": [],
                "rows": {"count": 2, "file": "tables/t0001.rows", "sha256": Sha256Digest::of(rows.as_bytes()), "hashesSha256": Sha256Digest::of(&hashes)},
            }],
            "links": [], "relationships": [],
            "queries": [{
                "id": "q0001", "name": "Invented query", "hidden": null, "typeCode": 0,
                "kind": "select", "sql": "SELECT [Units] FROM [Invented];", "parameters": [],
                "connection": null, "result": {
                    "columns": [{"name": "Units", "typeCode": 10, "type": "text", "scale": null}],
                    "count": 2, "file": "queries/q0001.rows", "sha256": Sha256Digest::of(results),
                }
            }],
            "forms": [], "reports": [], "macros": [], "modules": [], "findings": [],
            "complete": true,
        });
        let bundle = Self { fixture, oracle };
        bundle.write(ROWS, rows.as_bytes());
        bundle.write(HASHES, hashes);
        bundle.write(RESULTS, results);
        bundle.write("export.log", b"unread\xfflog");
        bundle.write_oracle();
        bundle
    }

    fn write(&self, file: &str, data: impl AsRef<[u8]>) {
        fs::write(self.fixture.dir().join(file), data).unwrap();
    }

    fn write_oracle(&self) {
        let text = match serde_json::from_value::<Oracle>(self.oracle.clone()) {
            Ok(oracle) => serde_json::to_string_pretty(&oracle),
            Err(_) => serde_json::to_string_pretty(&self.oracle),
        }
        .unwrap();
        self.write(ORACLE, text + "\n");
    }

    fn open(&self) -> Result<Bundle, Error> {
        open(self.fixture.dir())
    }

    fn remove(&self, file: &str) {
        fs::remove_file(self.fixture.dir().join(file)).unwrap();
    }
}

#[test]
fn rows_round_trip_without_losing_code_units_or_duplicate_rows() {
    let row = [
        text(&[0xfeff]),
        Cell::Binary([0xab, 0].to_vec()),
        Cell::Null,
        text(&[]),
        text(&[0x5c, 0x4e]),
        text(&[0xd800, 0, 9, 10, 13, 127, 0xd83d, 0xde00]),
    ];
    let hash = Sha256Digest::of(&expected_row_bytes());
    let mut count = 0;
    let bundle = visit_rows(
        TestBundle::new().fixture.dir(),
        &Limits::default(),
        |source, cells| {
            match (count, source) {
                (
                    0..=1,
                    RowSource::Table {
                        table,
                        hash: actual,
                    },
                ) => {
                    assert_eq!(table.id.ordinal(), 1);
                    assert_eq!(cells, row);
                    assert_eq!(actual, hash);
                }
                (2..=3, RowSource::Query(query)) => {
                    assert_eq!(query.id.ordinal(), 1);
                    let value = if count == 2 { "second" } else { "first" };
                    assert_eq!(cells, [Cell::Text(value.encode_utf16().collect())]);
                }
                _ => panic!("unexpected row or order"),
            }
            count += 1;
        },
    )
    .unwrap();
    assert_eq!(count, 4);
    assert_eq!(bundle.package.template_format, Some(2));
}

fn verify_exported_rows(name: &str) -> Bundle {
    let fixture = access::bundle(name);
    let mut tables = 0_u64;
    let mut queries = 0_u64;
    let bundle = visit_rows(
        fixture.dir(),
        &Limits::default(),
        |source, _| match source {
            RowSource::Table { .. } => tables += 1,
            RowSource::Query(_) => queries += 1,
        },
    )
    .unwrap_or_else(|error| panic!("exported fixture {name}: {error}"));
    assert_eq!(
        tables,
        bundle
            .oracle
            .tables
            .iter()
            .filter_map(|table| table.rows.as_ref())
            .map(|rows| rows.count)
            .sum::<u64>()
    );
    assert_eq!(
        queries,
        bundle
            .oracle
            .queries
            .iter()
            .filter_map(|query| query.result.as_ref())
            .map(|result| result.count)
            .sum::<u64>()
    );
    println!("{name}: {tables} table rows; {queries} query rows");
    bundle
}

macro_rules! exported_fixture {
    ($test:ident, $fixture:literal) => {
        #[test]
        fn $test() {
            verify_exported_rows($fixture);
        }
    };
}

exported_fixture!(synthetic1_fixture_round_trip, "synthetic1");
exported_fixture!(synthetic2_fixture_round_trip, "synthetic2");
exported_fixture!(synthetic3_fixture_round_trip, "synthetic3");
exported_fixture!(synthetic4_fixture_round_trip, "synthetic4");
exported_fixture!(synthetic6_fixture_round_trip, "synthetic6");

#[test]
fn synthetic_bundle_inventories_agree() {
    let mut differs = false;
    for name in [
        "synthetic1",
        "synthetic2",
        "synthetic3",
        "synthetic4",
        "synthetic5",
        "synthetic6",
    ] {
        let fixture = access::bundle(name);
        let result =
            inspect(fixture.dir()).unwrap_or_else(|error| panic!("fixture {name}: {error}"));
        let diagnostics = &result.bundle.package.diagnostic_counts_by_code;
        println!(
            "{name}: counts by code {diagnostics:?}; notExactInDouble {:?}",
            result.not_exact_in_double,
        );
        for diagnostic in &result.bundle.package.diagnostics {
            if diagnostic.code == codes::INVENTORY_DIFFERENCE {
                println!("{name}: ACC0806 {}", diagnostic.message);
            }
        }
        let expected = if name == "synthetic5" {
            InexactInDouble {
                currency: 2,
                decimal: 1,
                large_number: 2,
                ..InexactInDouble::default()
            }
        } else {
            InexactInDouble::default()
        };
        assert_eq!(result.not_exact_in_double, expected, "{name}");
        differs |= result.differs;
    }
    assert!(
        !differs,
        "the synthetic bundles must have no unexplained differences"
    );
}

#[test]
#[ignore = "requires paths to an export bundle and source template"]
fn sample_bundle_counts_match_its_input_package() {
    let path =
        PathBuf::from(std::env::var_os("RFM_ACCESS_EXPORT_SAMPLE_BUNDLE").expect("sample bundle"));
    let template = std::env::var_os("RFM_ACCESS_EXPORT_SAMPLE_PACKAGE").expect("sample package");
    let started = std::time::Instant::now();
    let checked = inspect(&path).unwrap_or_else(|_| panic!("sample bundle refused"));
    println!(
        "notExactInDouble {}",
        serde_json::to_string(&checked.not_exact_in_double).unwrap()
    );
    assert_eq!(checked.not_exact_in_double, InexactInDouble::default());
    println!(
        "bundle verification: {:.3} s",
        started.elapsed().as_secs_f64()
    );

    let started = std::time::Instant::now();
    let input = rfm_access::open_inventory(template)
        .unwrap_or_else(|_| panic!("sample input package refused"));
    println!("input inventory: {:.3} s", started.elapsed().as_secs_f64());
    let counts = &input.inventory.counts;
    let expected = (
        counts.tables,
        counts.fields,
        counts.rows,
        counts.relationships,
        counts.queries,
    );
    let oracle = &checked.bundle.oracle;
    let actual = (
        oracle.tables.len(),
        oracle.tables.iter().map(|table| table.fields.len()).sum(),
        oracle
            .tables
            .iter()
            .filter_map(|table| table.rows.as_ref())
            .map(|rows| rows.count)
            .sum(),
        oracle.relationships.len(),
        oracle.queries.len(),
    );
    println!("tables, fields, rows, relationships, queries: {actual:?}");
    assert_eq!(expected, (9, 87, 233, 5, 30));
    assert_eq!(actual, expected);
    assert_eq!(oracle.macros.len(), 4, "exclude the temporary engine macro");
    assert!(!checked.differs, "the sample inventories must agree");
    check_sample_comparison(&checked.bundle);
    check_sample_findings(oracle);
    check_sample_queries(&path, oracle);
}

fn check_sample_comparison(bundle: &Bundle) {
    let counts = &bundle.package.diagnostic_counts_by_code;
    assert_eq!(counts.len(), 2);
    assert_eq!(counts.get(&codes::UNHANDLED_TEXT), Some(&77));
    assert_eq!(counts.get(&codes::QUERY_NOT_RUN), Some(&9));
    println!(concat!(
        "| Diagnostic | Count | Outcome |\n",
        "|---|---:|---|\n",
        "| ACC0104 | 77 | Package text coverage warnings |\n",
        "| ACC0814 | 9 | Explained by the query outcome ledger |",
    ));
}

fn check_sample_findings(oracle: &Oracle) {
    use FindingDetail as F;

    let column_type = oracle
        .findings
        .iter()
        .find_map(|finding| match finding.detail {
            F::QueryNotRun {
                query,
                reason: QueryNotRunReason::ColumnType,
            } => Some(query),
            _ => None,
        });
    let mut counts = [0; 8];
    for finding in &oracle.findings {
        counts[match finding.detail {
            F::ComplexField {
                complex_kind: ComplexKind::Attachment,
                parent_rows: 9,
                entries: 9,
                ..
            } => 0,
            F::OpenedAtStart {
                forms: 2,
                reports: 0,
            } => 1,
            F::PackageCleaned {
                what: CleaningKind::SavedAt,
                count: 10,
            } => 2,
            F::PackageCleaned {
                what: CleaningKind::Printer,
                count: 180,
            } => 3,
            F::QueryNotRun { .. } => 4,
            F::StartsWith {
                r#macro: true,
                form: false,
            } => 5,
            F::SystemObjectsSkipped { count: 16 } => 6,
            F::UnknownType {
                object: ObjectId::Query { query: id },
                type_code: 101,
                ..
            } if Some(id) == column_type => 7,
            _ => panic!("unexpected sample exporter finding"),
        }] += 1;
    }
    assert_eq!(counts, [1, 1, 1, 1, 9, 1, 1, 1]);
    for findings in oracle
        .findings
        .chunk_by(|a, b| a.detail.order_key().0 == b.detail.order_key().0)
    {
        println!(
            "finding {}: {}",
            serde_json::to_string(&findings[0].detail.order_key().0).unwrap(),
            findings.len()
        );
    }
}

fn sample_query_plan(dir: &Path) -> [usize; 4] {
    let log = fs::read_to_string(dir.join("export.log")).expect("read sample export log");
    let mut plans = log
        .lines()
        .filter_map(|line| line.strip_prefix("Query results planned: "));
    let plan = plans.next().expect("sample query plan");
    assert!(plans.next().is_none(), "multiple sample query plans");
    let (attempts, skips) = plan.split_once("; skipped: ").expect("sample plan counts");
    let (skipped, reasons) = skips.split_once(" (failed=").expect("sample failure count");
    let (failed, parameters) = reasons
        .strip_suffix(").")
        .and_then(|reasons| reasons.split_once(", parameters="))
        .expect("sample parameter count");
    [attempts, skipped, failed, parameters]
        .map(|value| serde_json::from_str(value).unwrap_or_else(|_| panic!("sample plan number")))
}

fn check_sample_queries(dir: &Path, oracle: &Oracle) {
    let [attempts, skipped, planned_failed, planned_parameters] = sample_query_plan(dir);
    let (mut results, mut preflight_failed, mut parameters, mut failed_after_plan, mut column_type) =
        (0, 0, 0, 0, 0);
    for query in &oracle.queries {
        let mut reasons = oracle.findings.iter().filter_map(|finding| {
            if let FindingDetail::QueryNotRun { query: id, reason } = finding.detail
                && id == query.id
            {
                Some(reason)
            } else {
                None
            }
        });
        match (
            query.result.is_some(),
            query.parameters.as_deref(),
            reasons.next(),
        ) {
            (true, Some([]), None) => results += 1,
            (
                false,
                None,
                Some(QueryNotRunReason::Failed {
                    failure: ReadFailure::EngineError { error: 3085 },
                }),
            ) => preflight_failed += 1,
            (false, Some([_, ..]), Some(QueryNotRunReason::Parameters)) => parameters += 1,
            (false, Some([]), Some(QueryNotRunReason::Failed { .. })) => failed_after_plan += 1,
            (false, Some([]), Some(QueryNotRunReason::ColumnType)) => column_type += 1,
            _ => panic!("unexpected sample query outcome"),
        }
        assert!(reasons.next().is_none(), "multiple sample query outcomes");
    }
    let sql = oracle
        .queries
        .iter()
        .filter(|query| !query.sql.is_empty())
        .count();
    println!(
        "queries with SQL: {sql}; planned attempts: {attempts}; preflight refusals: {skipped} (engineError 3085: {preflight_failed}; parameters: {parameters}); results: {results}; attempted failures: {failed_after_plan}; columnType: {column_type}"
    );
    assert_eq!(
        (preflight_failed, parameters),
        (planned_failed, planned_parameters)
    );
    assert_eq!(skipped, preflight_failed + parameters);
    assert_eq!(attempts, results + failed_after_plan + column_type);
    assert_eq!(sql, attempts + skipped);
    assert_eq!(
        (
            sql,
            attempts,
            results,
            preflight_failed,
            parameters,
            failed_after_plan,
            column_type
        ),
        (30, 22, 21, 6, 2, 0, 1)
    );
}

fn write_oracle(dir: &Path, oracle: &Oracle) {
    fs::write(
        dir.join(ORACLE),
        serde_json::to_string_pretty(oracle).unwrap() + "\n",
    )
    .unwrap();
}

#[test]
fn autonumber_and_yes_no_required_flags_agree_without_rewriting_them() {
    let fixture = access::bundle("synthetic1");
    let result = inspect(fixture.dir()).unwrap();
    assert!(!result.differs);
    let Bundle {
        oracle, package, ..
    } = result.bundle;
    let engine = &oracle.tables[0];
    let packaged = package
        .inventory
        .tables
        .iter()
        .filter_map(rfm_access::inventory::InventoryEntry::as_read)
        .find(|table| table.name.as_str() == engine.name)
        .unwrap();
    for (code, auto_number) in [(1, false), (4, true)] {
        let column = engine
            .fields
            .iter()
            .find(|field| field.type_code == code && field.auto_number == auto_number)
            .unwrap();
        assert!(!column.required);
        assert!(
            packaged
                .fields
                .iter()
                .any(|field| field.name.as_str() == column.name && field.required)
        );
    }
}

#[test]
fn ordinary_required_flags_must_agree() {
    let fixture = access::bundle("synthetic1");
    let mut oracle = open(fixture.dir()).unwrap().oracle;
    let field = oracle.tables[0]
        .fields
        .iter_mut()
        .find(|field| field.type_code == 10 && field.required)
        .unwrap();
    field.required = false;
    write_oracle(fixture.dir(), &oracle);

    let result = inspect(fixture.dir()).unwrap();
    assert!(result.differs);
    let difference = result
        .bundle
        .package
        .diagnostics
        .iter()
        .find(|item| item.code == codes::INVENTORY_DIFFERENCE)
        .unwrap();
    assert_eq!(difference.message, "field required");
}

#[test]
fn a_multi_valued_long_agrees_between_package_and_engine() {
    let fixture = access::bundle("synthetic2");
    let result = inspect(fixture.dir()).unwrap();
    assert!(!result.differs);
    let engine = result
        .bundle
        .oracle
        .tables
        .iter()
        .find(|table| table.name == "Item")
        .unwrap();
    assert!(
        engine
            .fields
            .iter()
            .any(|field| field.name == "Numbers" && field.type_code == 104)
    );
    let packaged = result
        .bundle
        .package
        .inventory
        .tables
        .iter()
        .filter_map(rfm_access::inventory::InventoryEntry::as_read)
        .find(|table| table.name.as_str() == engine.name)
        .unwrap();
    assert!(packaged.fields.iter().any(|field| {
        field.name.as_str() == "Numbers"
            && field.complex_type.as_deref() == Some("MSysComplexType_Long")
    }));
}

#[test]
fn a_query_result_missing_without_a_finding_warns_without_a_difference() {
    let fixture = access::bundle("synthetic1");
    let mut oracle = open(fixture.dir()).unwrap().oracle;
    let finding = oracle
        .findings
        .iter()
        .position(|finding| matches!(finding.detail, FindingDetail::QueryNotRun { .. }))
        .unwrap();
    oracle.findings.remove(finding);
    write_oracle(fixture.dir(), &oracle);

    let result = inspect(fixture.dir()).unwrap();
    assert!(!result.differs);
    let mut warnings = result
        .bundle
        .package
        .diagnostics
        .iter()
        .filter(|item| item.code == codes::QUERY_NOT_RUN && item.severity == Severity::Warning);
    assert_eq!(
        warnings.next().unwrap().message,
        "Query result not exported: no finding."
    );
    assert!(warnings.next().is_none());
}

#[test]
fn engine_sql_replaces_package_sql_and_answers_the_missing_sql_diagnostic() {
    const QUERY_PART: &str = "template/database/objects/queryRemote.txt";
    for source in ["Operation =1\n", "dbMemo \"SQL\" =\"DELETE FROM Local;\"\n"] {
        let fixture = access::bundle("synthetic2");
        let bytes = access::fixture("synthetic2")
            .replace_file(QUERY_PART, source)
            .build();
        let mut oracle = open(fixture.dir()).unwrap().oracle;
        oracle.package.bytes = bytes.len() as u64;
        oracle.package.sha256 = Sha256Digest::of(&bytes);
        write_oracle(fixture.dir(), &oracle);
        fs::write(fixture.path(), &bytes).unwrap();
        let engine = oracle
            .queries
            .iter()
            .find(|q| q.connection.is_some())
            .unwrap();

        let previous = open(fixture.dir()).unwrap();
        assert_eq!(
            previous
                .package
                .diagnostic_counts_by_code
                .contains_key(&codes::QUERY_NEEDS_ENGINE),
            source.starts_with("Operation")
        );
        let result = inspect(fixture.dir()).unwrap();
        assert!(!result.differs);
        let package = &result.bundle.package;
        let query = package
            .inventory
            .queries
            .iter()
            .filter_map(rfm_access::inventory::InventoryEntry::as_read)
            .find(|q| q.name.as_str() == engine.name)
            .unwrap();
        assert_eq!(query.sql_source, SqlSource::Engine);
        assert_eq!(query.sql.as_deref(), Some(engine.sql.as_str()));
        assert_eq!(query.first_keyword.as_deref(), Some("SELECT"));
        assert!(
            !package
                .diagnostic_counts_by_code
                .contains_key(&codes::QUERY_NEEDS_ENGINE)
        );
        assert!(
            package
                .diagnostics
                .iter()
                .all(|diagnostic| diagnostic.code != codes::QUERY_NEEDS_ENGINE)
        );
    }
}

#[test]
fn synthetic5_fixture_round_trip() {
    let bundle = verify_exported_rows("synthetic5");
    let divide = bundle
        .oracle
        .queries
        .iter()
        .find(|query| query.name == "Divide")
        .unwrap();
    assert!(divide.result.is_none());
    assert!(bundle.oracle.findings.iter().any(|finding| matches!(
        finding.detail,
        FindingDetail::QueryNotRun {
            query,
            reason: QueryNotRunReason::Failed {
                failure: ReadFailure::EngineError { error: -2_147_352_558 }
            }
        } if query == divide.id
    )));
}

#[test]
fn sql_literals_round_trip_exported_table_rows() {
    let mut proved = 0;
    let mut non_finite = [(0, 0), (0, 0)];
    for (number, name) in (1..=6).map(|n| (n, format!("synthetic{n}"))) {
        let fixture = access::bundle(&name);
        visit_rows(fixture.dir(), &Limits::default(), |source, row| {
            let RowSource::Table { table, hash } = source else {
                return;
            };
            if number == 5 && table.name == "Edge" {
                return; // The edge-type proof is counted separately.
            }
            if number == 5 && table.name == "NonFinite" {
                for (i, (field, cell)) in table.fields.iter().zip(row).skip(1).enumerate() {
                    use super::data::{SqlType, encode_literal};
                    match encode_literal(SqlType::for_field(field).unwrap(), cell) {
                        Err(super::data::ValueError::NonFinite) => non_finite[i].0 += 1,
                        value => {
                            assert_eq!(value.unwrap(), "NULL");
                            non_finite[i].1 += 1;
                        }
                    }
                }
            } else {
                assert_eq!(
                    super::rows::hash_row(&sql_literal_round_trip(table, row)),
                    hash,
                    "{name}: {}",
                    table.name
                );
                proved += 1;
            }
        })
        .unwrap();
    }
    assert_eq!(proved, 25);
    assert_eq!(non_finite, [(1, 2), (2, 1)]);
}

#[test]
fn sql_literals_prove_edge_types_without_carrying_the_table() {
    let fixture = access::bundle("synthetic5");
    let mut proved = 0;
    visit_rows(fixture.dir(), &Limits::default(), |source, row| {
        if let RowSource::Table { table, hash } = source
            && table.name == "Edge"
        {
            assert_eq!(
                super::rows::hash_row(&sql_literal_round_trip(table, row)),
                hash
            );
            proved += 1;
        }
    })
    .unwrap();
    assert_eq!(proved, 28);
}

fn sql_literal_round_trip(table: &super::Table, row: &[Cell]) -> super::Row {
    use super::data::{SqlType, decode_literal, encode_literal};
    table
        .fields
        .iter()
        .filter(|field| field.in_row)
        .zip(row)
        .map(|(field, cell)| {
            let kind = SqlType::for_field(field).unwrap();
            let literal = encode_literal(kind, cell).unwrap();
            let mut input = literal.as_str();
            let loaded = decode_literal(kind, &mut input).unwrap();
            assert!(input.is_empty());
            loaded
        })
        .collect()
}

#[test]
fn sql_type_forms() {
    use super::ValueType;
    use super::data::{SqlType, encode_literal, sql::hash_term};
    let rows = [
        ("yes_no", ValueType::YesNo, "1"),
        ("byte", ValueType::Byte, "255"),
        ("integer", ValueType::Integer, "-32768"),
        ("long_integer", ValueType::LongInteger, "-2147483648"),
        ("auto_number", ValueType::LongInteger, "42"),
        (
            "large_number",
            ValueType::LargeNumber,
            "9223372036854775807",
        ),
        ("single", ValueType::Single, "80000000"),
        ("double", ValueType::Double, "0000000000000001"),
        ("currency", ValueType::Currency, "922337203685477.5807"),
        (
            "decimal",
            ValueType::Decimal,
            "999999999999999999.9999999999",
        ),
        ("date_time", ValueType::DateTime, "0100-01-01T00:00:00.001"),
        ("short_text", ValueType::Text, "'"),
        ("long_text", ValueType::LongText, "a\nGO\nb"),
        ("hyperlink", ValueType::LongText, "a#$(x)#"),
        (
            "replication_id",
            ValueType::Guid,
            "00000000-0000-0000-0000-000000000001",
        ),
        ("ole_object", ValueType::OleObject, ""),
    ];
    let bundle = TestBundle::new();
    let oracle: Oracle = serde_json::from_value(bundle.oracle.clone()).unwrap();
    for (name, value_type, value) in rows {
        let mut field = oracle.tables[0].fields[0].clone();
        field.value_type = Some(value_type);
        field.size = 12;
        field.auto_number = name == "auto_number";
        field.precision = Some(28);
        field.scale = Some(10);
        let kind = SqlType::for_field(&field).unwrap();
        let cell = if value_type == ValueType::OleObject {
            Cell::Binary(vec![0, 0xFE])
        } else {
            Cell::Text(value.encode_utf16().collect())
        };
        let mut snapshot = format!(
            "[c] {kind}\n{}\n{}",
            encode_literal(kind, &cell).unwrap(),
            hash_term(kind, "c")
        );
        let more = match name {
            "date_time" => Some(Cell::Text(
                "9999-12-31T23:59:59.999".encode_utf16().collect(),
            )),
            "long_text" => Some(text(&[0x0, 0xD800])),
            _ => None,
        };
        if let Some(cell) = more {
            snapshot.push('\n');
            snapshot.push_str(&encode_literal(kind, &cell).unwrap());
        }
        insta::assert_snapshot!(format!("sql_{name}"), snapshot);
    }
}

#[test]
fn sql_names_are_quoted_and_constraint_names_are_disjoint() {
    use super::data::{plan::plan, sql};
    let bundle = TestBundle::new();
    let mut oracle: Oracle = serde_json::from_value(bundle.oracle.clone()).unwrap();
    let table = &mut oracle.tables[0];
    table.name = r"C:\folder\..\t %/?ñ]".to_owned();
    table.fields.truncate(1);
    table.fields[0].name = "Field %/?ñ]".into();
    table.fields[0].size = 20;
    table.indexes = vec![
        serde_json::from_value(json!({
            "name":"key", "fields":[{"name":"Field %/?ñ]", "descending":true}],
            "primary":true, "unique":true, "ignoreNulls":false, "required":true, "foreign":false
        }))
        .unwrap(),
    ];
    let id = table.id;
    let mut collision = table.clone();
    collision.name = "PK_T0001".into();
    collision.id = serde_json::from_value(json!("t0002")).unwrap();
    oracle.tables.push(collision);
    let plans = plan(&oracle);
    let chosen = &plans[&id];
    assert!(chosen.reasons.is_empty());
    #[expect(clippy::disallowed_types, reason = "a synthetic SQL definition")]
    let mut definition = Vec::new();
    sql::definition(&mut definition, chosen).unwrap();
    insta::assert_snapshot!(String::from_utf8(definition).unwrap(), @r"
    CREATE TABLE [dbo].[C:\folder\..\t %/?ñ]]] (
        [Field %/?ñ]]] nvarchar(20) NOT NULL,
        CONSTRAINT [pk_t0001_1] PRIMARY KEY ([Field %/?ñ]]] DESC)
    );
    ");

    let field_name = "Field$(SqlCmd)";
    oracle.tables[0].fields[0].name = field_name.into();
    oracle.tables[0].indexes[0].fields[0].name = field_name.into();
    assert_eq!(
        plan(&oracle)[&id].reasons,
        [(crate::codes::SQL_NAME, Some(0))].into()
    );
}

#[test]
fn sql_names_refuse_both_fields_of_the_measured_trailing_space_pair() {
    use super::data::plan::plan;
    let mut oracle = sql_single_field_oracle();
    let table = &mut oracle.tables[0];
    let id = table.id;
    table.fields[0].name = "a  ".into();
    let mut second = table.fields[0].clone();
    second.name = "a".into();
    table.fields.push(second);

    assert_eq!(
        plan(&oracle)[&id].reasons,
        [
            (crate::codes::SQL_NAME, Some(0)),
            (crate::codes::SQL_NAME, Some(1)),
        ]
        .into()
    );
}

#[test]
fn sql_refuses_temporary_table_names_but_not_field_names() {
    let bundle = TestBundle::new();
    let mut oracle: Oracle = serde_json::from_value(bundle.oracle.clone()).unwrap();
    let table = &mut oracle.tables[0];
    table.fields.truncate(1);
    table.fields[0].name = "#Column".into();
    table.fields[0].size = 20;
    let id = table.id;
    assert!(super::data::plan::plan(&oracle)[&id].reasons.is_empty());
    oracle.tables[0].name = "#Table".into();
    let plans = super::data::plan::plan(&oracle);
    assert_eq!(plans[&id].reasons, [(crate::codes::SQL_NAME, None)].into());
}

#[test]
fn sql_plan_lists_multiple_schema_and_value_refusals() {
    use super::data::plan::plan;
    let bundle = TestBundle::new();
    let mut oracle: Oracle = serde_json::from_value(bundle.oracle.clone()).unwrap();
    let table = &mut oracle.tables[0];
    table.name = "Too $(long)".into();
    table.indexes = vec![
        serde_json::from_value(json!({
            "name":"key", "fields":[{"name":"Units", "descending":false}],
            "primary":true, "unique":true, "ignoreNulls":false, "required":true, "foreign":false
        }))
        .unwrap(),
    ];
    table.fields[0].size = 2;
    table.fields[0].required = true;
    table.fields[0].expression = Some("1+1".into());
    let mut withheld = table.clone();
    withheld.id = serde_json::from_value(json!("t0002")).unwrap();
    withheld.name = "Withheld".into();
    withheld.indexes.clear();
    withheld.fields.truncate(1);
    withheld.fields[0].expression = None;
    withheld.rows = None;
    let id = table.id;
    let other = withheld.id;
    oracle.tables.push(withheld);
    let mut plans = plan(&oracle);
    let chosen = plans.get_mut(&id).unwrap();
    chosen.literals(&[
        Cell::Null,
        Cell::Binary(vec![0xAB]),
        Cell::Null,
        text(&[]),
        text(&[]),
        text(&[]),
    ]);
    let shown = |p: &super::data::plan::TablePlan<'_>| {
        p.reasons
            .iter()
            .map(|(code, i)| {
                format!(
                    "{code} {}",
                    i.map_or("-", |i| p.table.fields[i].name.as_str())
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
    };
    insta::assert_snapshot!(shown(chosen), @r"
    ACC0701 Leading
    ACC0702 Photo
    ACC0703 Bytes
    ACC0703 Nullable
    ACC0703 Empty
    ACC0703 NotNull
    ACC0707 -
    ACC0708 Units
    ACC0709 Leading
    ");
    insta::assert_snapshot!(shown(&plans[&other]), @"ACC0704 -");
}

#[test]
fn sql_refusal_for_overlong_short_text() {
    use super::data::{SqlType, ValueError, encode_literal};
    let encode = |s: &str| {
        encode_literal(
            SqlType::ShortText(2),
            &Cell::Text(s.encode_utf16().collect()),
        )
    };
    assert!(encode("🧪").is_ok());
    assert_eq!(encode("a🧪"), Err(ValueError::OutsideColumn));
}

#[test]
fn sql_refusal_for_decimal_outside_column() {
    use super::data::{SqlType, ValueError, encode_literal};
    let encode = |s: &str| {
        encode_literal(
            SqlType::Decimal {
                precision: 3,
                scale: 1,
            },
            &Cell::Text(s.encode_utf16().collect()),
        )
    };
    assert!(encode("99.9").is_ok());
    assert_eq!(
        [encode("100.0"), encode("0.01")],
        [
            Err(ValueError::OutsideColumn),
            Err(ValueError::OutsideColumn)
        ]
    );
}

fn sql_single_field_oracle() -> Oracle {
    let mut oracle: Oracle = serde_json::from_value(TestBundle::new().oracle.clone()).unwrap();
    let table = &mut oracle.tables[0];
    table.fields.truncate(1);
    table.fields[0].size = 20;
    table.indexes.clear();
    oracle
}

fn sql_calculated_oracle() -> Oracle {
    let mut oracle = sql_single_field_oracle();
    let table = &mut oracle.tables[0];
    let mut field = table.fields[0].clone();
    field.name = "Calculated".into();
    field.size = 23;
    field.expression = Some(r#"[Leading] & "🧪'""#.into());
    table.fields.push(field);
    oracle
}

#[test]
fn sql_calculated_text_is_computed_not_inserted() {
    use super::data::{plan::plan, sql};
    let oracle = sql_calculated_oracle();
    let id = oracle.tables[0].id;
    let mut plan = plan(&oracle).remove(&id).unwrap();
    assert!(
        plan.reasons.is_empty(),
        "proved text calculation must carry"
    );
    let text = |s: &str| Cell::Text(s.encode_utf16().collect());
    assert_eq!(
        plan.literals(&[Cell::Null, text("🧪'")]),
        Some(vec!["NULL".into()]),
        "DAO's computed value must not be inserted"
    );
    assert!(!sql::insert_prefix(&plan).contains("Calculated"));
    let mut definition = Vec::new();
    sql::definition(&mut definition, &plan).unwrap();
    let definition = String::from_utf8(definition).unwrap();
    assert!(definition.contains("[Calculated] AS (CONVERT(nvarchar(23), CASE WHEN DATALENGTH("));
    assert!(
        definition.contains("COALESCE([Leading], N'') + CONVERT(nvarchar(max), 0x3ED8EADD2700)")
    );
}

#[test]
fn sql_calculated_refuses_oracle_disagreement_by_field() {
    use super::data::plan::plan;
    let oracle = sql_calculated_oracle();
    let id = oracle.tables[0].id;
    let mut plan = plan(&oracle).remove(&id).unwrap();
    assert!(
        plan.reasons.is_empty(),
        "the expression must be planned before row proof"
    );
    assert!(plan.literals(&[Cell::Null, Cell::Null]).is_none());
    assert_eq!(
        plan.reasons,
        [(crate::codes::SQL_CALCULATED_FIELD, Some(1))].into()
    );
}

#[test]
fn sql_calculated_refuses_other_constructs_or_truncation() {
    use super::data::plan::plan;
    let mut oracle = sql_calculated_oracle();
    let id = oracle.tables[0].id;
    let seventeen_terms = [r#""""#; 17].join(" & ");
    for expression in [
        "Now()",
        r#"DLookup("a", "b")"#,
        "[Leading].[Leading]",
        "[Calculated]",
        r#"[Leading] + "a""#,
        r#"[Leading] & "🧪'x""#,
        r#""a""b""#,
        &seventeen_terms,
    ] {
        oracle.tables[0].fields[1].expression = Some(expression.into());
        assert_eq!(
            plan(&oracle)[&id].reasons,
            [(crate::codes::SQL_CALCULATED_FIELD, Some(1))].into(),
            "unexpected acceptance: {expression}"
        );
    }
}

#[test]
fn sql_calculated_refuses_ineligible_inputs_and_results() {
    use super::data::plan::plan;
    for (condition, mutate) in [
        (
            "non-text input",
            (|table: &mut super::Table| {
                table.fields[0].value_type = Some(super::ValueType::LongInteger);
            }) as fn(&mut super::Table),
        ),
        ("required result", |table| table.fields[1].required = true),
        ("empty result allowed", |table| {
            table.fields[1].allow_zero_length = true
        }),
        ("indexed result", |table| {
            table.indexes.push(
                serde_json::from_value(json!({
                    "name": "idx", "fields": [{"name": "Calculated", "descending": false}],
                    "primary": false, "unique": false, "ignoreNulls": false, "required": false,
                    "foreign": false
                }))
                .unwrap(),
            );
        }),
    ] {
        let mut oracle = sql_calculated_oracle();
        let id = oracle.tables[0].id;
        mutate(&mut oracle.tables[0]);
        assert_eq!(
            plan(&oracle)[&id].reasons,
            [(codes::SQL_CALCULATED_FIELD, Some(1))].into(),
            "{condition}"
        );
    }

    let mut oracle = sql_calculated_oracle();
    let table = &mut oracle.tables[0];
    let id = table.id;
    table.fields.remove(0);
    table.fields[0].expression = Some(r#""not stored""#.into());
    assert_eq!(
        plan(&oracle)[&id].reasons,
        [(codes::SQL_CALCULATED_FIELD, Some(0))].into()
    );
}

#[test]
fn sql_refusal_for_primary_key_over_900_bytes() {
    use super::data::plan::plan;
    let mut oracle = sql_single_field_oracle();
    let table = &mut oracle.tables[0];
    table.fields[0].size = 225;
    let mut other = table.fields[0].clone();
    other.name = "Other".into();
    table.fields.push(other);
    let first = &table.fields[0].name;
    table.indexes.push(
        serde_json::from_value(json!({
            "name": "key",
            "fields": [{"name": first, "descending": false}, {"name": "Other", "descending": false}],
            "primary": true, "unique": true, "ignoreNulls": false, "required": true, "foreign": false
        }))
        .unwrap(),
    );
    let id = table.id;
    assert!(plan(&oracle)[&id].reasons.is_empty());
    oracle.tables[0].fields[1].size = 226;
    assert_eq!(
        plan(&oracle)[&id].reasons,
        [(crate::codes::SQL_PRIMARY_KEY, None)].into()
    );
}

#[test]
fn sql_refusal_for_blank_long_or_control_names() {
    use super::data::plan::plan;
    let mut oracle = sql_single_field_oracle();
    let id = oracle.tables[0].id;
    oracle.tables[0].name = "🧪".repeat(64);
    assert!(plan(&oracle)[&id].reasons.is_empty());
    let reasons = ["   ".into(), "🧪".repeat(65), "a\u{1}b".into()].map(|name| {
        oracle.tables[0].name = name;
        plan(&oracle).remove(&id).unwrap().reasons
    });
    assert_eq!(
        reasons,
        std::array::from_fn(|_| [(crate::codes::SQL_NAME, None)].into())
    );
}

#[test]
fn sql_refusal_for_case_and_trailing_space_collisions() {
    use super::data::plan::plan;
    let mut oracle = sql_single_field_oracle();
    let id = oracle.tables[0].id;
    oracle.tables[0].name = "Shared".into();
    let mut second = oracle.tables[0].clone();
    second.id = serde_json::from_value(json!("t0002")).unwrap();
    second.name = "sHARED ".into();
    oracle.tables.push(second);
    for candidate in plan(&oracle).values() {
        assert_eq!(candidate.reasons, [(crate::codes::SQL_NAME, None)].into());
    }

    oracle.tables.pop();
    oracle.tables[0].fields[0].name = "Shared".into();
    let mut duplicate = oracle.tables[0].fields[0].clone();
    duplicate.name = "sHARED ".into();
    oracle.tables[0].fields.push(duplicate);
    assert_eq!(
        plan(&oracle)[&id].reasons,
        [
            (crate::codes::SQL_NAME, Some(0)),
            (crate::codes::SQL_NAME, Some(1))
        ]
        .into()
    );
}

#[test]
fn sql_refusal_for_a_second_autonumber() {
    use super::{ValueType, data::plan::plan};
    let mut oracle = sql_single_field_oracle();
    let table = &mut oracle.tables[0];
    let id = table.id;
    table.fields[0].value_type = Some(ValueType::LongInteger);
    table.fields[0].auto_number = true;
    assert!(plan(&oracle)[&id].reasons.is_empty());
    let mut second = oracle.tables[0].fields[0].clone();
    second.name = "Other".into();
    oracle.tables[0].fields.push(second);
    assert_eq!(
        plan(&oracle)[&id].reasons,
        [(crate::codes::SQL_UNMAPPED_FIELD, Some(1))].into()
    );
}

#[test]
fn sql_reports_an_undescribed_table_and_does_not_publish() {
    use super::{Finding, FindingDetail, ObjectKind, ReadFailure, ReadFailureObject};

    let fixture = access::bundle("synthetic3");
    let mut oracle = open(fixture.dir()).unwrap().oracle;
    let missing = oracle.tables.pop().unwrap();
    let name = missing.name;
    let rows = fixture
        .dir()
        .join("oracle")
        .join(missing.rows.unwrap().file);
    fs::remove_file(rows.with_extension("hashes")).unwrap();
    fs::remove_file(rows).unwrap();
    oracle.findings.push(Finding {
        exporter: oracle.exporter.clone(),
        detail: FindingDetail::ReadFailed {
            object: ReadFailureObject::Description {
                name: name.clone(),
                object_kind: ObjectKind::Table,
            },
            failure: ReadFailure::EngineError { error: 3167 },
        },
    });
    oracle.findings.sort_by_key(|f| f.detail.order_key().0);
    write_oracle(fixture.dir(), &oracle);

    let workspace = Fixture::new("sentinel", b"");
    let out = workspace.dir().join("project");
    let report = super::data::write_project(fixture.dir(), &out).unwrap();
    assert!(
        !report.published,
        "an undescribed table must block publication"
    );
    assert!(!out.exists());
    let shown = serde_json::to_value(report).unwrap();
    assert_eq!(
        shown["undescribedTables"],
        json!([{"name": name, "code": "ACC0815", "severity": "warning"}])
    );
    let counts = &shown["counts"];
    assert_eq!(counts["undescribedTables"], 1);
    assert_eq!(counts["byCode"]["ACC0815"], 1);
    assert_eq!(counts["carried"], 1);
    assert_eq!(counts["refused"], 0);
    assert_eq!(counts["rowsProved"], 2);
    assert_eq!(counts["files"], 0);
    assert!(!counts.to_string().contains(&name));
}

#[test]
fn sql_report_omits_unknown_hidden_flag() {
    let fixture = access::bundle("synthetic1");
    let mut oracle = open(fixture.dir()).unwrap().oracle;
    oracle.tables[0].hidden = None;
    write_oracle(fixture.dir(), &oracle);

    let workspace = Fixture::new("sentinel", b"");
    let out = workspace.dir().join("project");
    let report = super::data::write_project(fixture.dir(), &out).unwrap();
    assert!(report.published);
    let json = serde_json::to_value(report).unwrap();
    assert!(json["tables"][0].get("hidden").is_none());
}

#[test]
fn sql_refuses_withheld_table_rows_even_when_a_payload_exists() {
    use super::{
        Finding, FindingDetail, ObjectId, ReadFailure, ReadFailureObject, data::write_project,
    };

    let fixture = access::bundle("synthetic1");
    let original = open(fixture.dir()).unwrap().oracle;
    let table = original.tables[0].id;
    let object = ObjectId::Table { table };
    for (detail, field) in [
        (
            FindingDetail::TableTooLarge {
                table,
                count: 3,
                limit: 2,
            },
            None,
        ),
        (
            FindingDetail::ValueTooLarge {
                object,
                column: std::num::NonZeroU32::MIN,
                count: 1,
                bytes: 11,
                limit: 10,
            },
            Some(original.tables[0].fields[0].name.as_str()),
        ),
        (
            FindingDetail::RowTooLarge {
                object,
                count: 1,
                bytes: 11,
                limit: 10,
            },
            None,
        ),
        (
            FindingDetail::ReadFailed {
                object: ReadFailureObject::TableRows { table },
                failure: ReadFailure::EngineError { error: 3167 },
            },
            None,
        ),
    ] {
        let mut oracle = original.clone();
        oracle.findings.push(Finding {
            exporter: oracle.exporter.clone(),
            detail,
        });
        oracle
            .findings
            .sort_by_key(|finding| finding.detail.order_key().0);
        write_oracle(fixture.dir(), &oracle);
        let output = Fixture::new("sentinel", b"");
        let out = output.dir().join("project");
        let report = serde_json::to_value(write_project(fixture.dir(), &out).unwrap()).unwrap();
        assert_eq!(report["tables"][0]["carried"], false);
        let reason = &report["tables"][0]["reasons"][0];
        assert_eq!(reason["code"], "ACC0704");
        assert_eq!(
            reason.get("field").and_then(serde_json::Value::as_str),
            field
        );
        assert!(!out.join("Tables/t0001.sql").exists());
    }
}

#[test]
fn sql_project_proves_calculations_against_dao_rows() {
    use super::data::{verify_project, write_project};
    let fixture = access::bundle("calculated-text");
    let output = Fixture::new("sentinel", b"");
    let project = output.dir().join("project");
    let report = write_project(fixture.dir(), &project).unwrap();
    assert!(
        report.published,
        "the SQL load must prove against DAO: {report:?}"
    );
    let report = serde_json::to_value(report).unwrap();
    assert_eq!(report["counts"]["carried"], 1);
    assert_eq!(report["counts"]["refused"], 1);
    assert_eq!(report["tables"][0]["rowsProved"], 7);
    assert_eq!(
        report["tables"][1]["reasons"],
        json!([{"code": "ACC0701", "field": "UpperText"}])
    );
    assert!(!project.join("Tables/t0002.sql").exists());
    insta::assert_snapshot!(fs::read_to_string(project.join("Tables/t0001.sql")).unwrap(), @r"
    CREATE TABLE [dbo].[TextSamples] (
        [Id] int NOT NULL,
        [InputA] nvarchar(20) NULL,
        [InputB] nvarchar(20) NULL,
        [SameText] AS (CONVERT(nvarchar(243), CASE WHEN DATALENGTH([InputA]) = 0 THEN NULL ELSE [InputA] END)),
        [EmptyLiteral] AS (CONVERT(nvarchar(243), CASE WHEN DATALENGTH(N'') = 0 THEN NULL ELSE N'' END)),
        [Joined] AS (CONVERT(nvarchar(243), CASE WHEN DATALENGTH(COALESCE([InputA], N'') + COALESCE([InputB], N'')) = 0 THEN NULL ELSE COALESCE([InputA], N'') + COALESCE([InputB], N'') END)),
        [Labelled] AS (CONVERT(nvarchar(243), CASE WHEN DATALENGTH(COALESCE([InputA], N'') + CONVERT(nvarchar(max), 0x270087653ED8EADD) + COALESCE([InputB], N'')) = 0 THEN NULL ELSE COALESCE([InputA], N'') + CONVERT(nvarchar(max), 0x270087653ED8EADD) + COALESCE([InputB], N'') END)),
        CONSTRAINT [pk_t0001] PRIMARY KEY ([Id] ASC)
    );
    ");

    let script_path = project.join("Script.PostDeployment.sql");
    let script = fs::read_to_string(&script_path).unwrap();
    let changed = script.replace("N'plain'", "N'changed'");
    assert_ne!(script, changed, "edit a stored input in the generated load");
    fs::write(script_path, changed).unwrap();
    let proof = verify_project(fixture.dir(), &project).unwrap();
    let differences = serde_json::to_value(proof.differences).unwrap();
    assert_eq!(
        differences,
        json!([{"table": "t0001", "key": ["7"], "missing": 0, "extra": 0, "changed": 1}])
    );
    assert_eq!(
        report["counts"]["textDisallowingEmpty"], 0,
        "computed fields do not lose their empty-text restriction"
    );
}

#[test]
fn sql_project_proves_attachments_against_dao_rows() {
    let fixture = access::bundle("attachments");
    let output = Fixture::new("sentinel", b"");
    let project = output.dir().join("project");
    let report = super::data::write_project(fixture.dir(), &project).unwrap();
    assert!(
        report.published,
        "the SQL load must prove original attachment bytes and links against DAO: {report:?}"
    );
    let report = serde_json::to_value(report).unwrap();
    assert_eq!(report["tables"][0]["rowsProved"], 3);
    assert_eq!(report["tables"][0]["attachments"][0]["rowsProved"], 6);
    assert_eq!(report["tables"][0]["attachments"][1]["rowsProved"], 1);
    let script_path = project.join("Script.PostDeployment.sql");
    let script = fs::read_to_string(&script_path).unwrap();
    assert!(script.contains("[dbo].[Documents__Files__attachments]"));
    assert!(script.contains("[dbo].[Documents__Other__attachments]"));
    assert!(script.contains("0x);"), "a zero-byte payload is not NULL");
    assert!(
        script.find("INSERT INTO [dbo].[Documents]").unwrap()
            < script
                .find("INSERT INTO [dbo].[Documents__Files__attachments]")
                .unwrap()
    );
    let clean = super::data::verify_project(fixture.dir(), &project).unwrap();
    assert!(clean.differences.is_empty());
    let source = fs::read_to_string(fixture.dir().join("oracle/tables/t0001-a3.jsonl")).unwrap();
    let sql = "    INSERT INTO [dbo].[Documents__Files__attachments]";
    for (before, after, label, file_name) in [
        ("0x424D", "0x424E", "left", "blocks.bmp"),
        ("N'packed.zip'", "N'passed.zip'", "left", "packed.zip"),
        (
            "VALUES (1, N'right', 1,",
            "VALUES (2, N'none', 1,",
            "right",
            "repeat.txt",
        ),
    ] {
        use base64::{Engine as _, engine::general_purpose::STANDARD};
        let mut row = source
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .find(|row| row["key"][1] == label)
            .unwrap();
        let index = row["files"]
            .as_array()
            .unwrap()
            .iter()
            .position(|file| file["name"] == file_name)
            .unwrap();
        let missing: Sha256Digest =
            serde_json::from_value(row["files"][index]["rowSha256"].clone()).unwrap();
        match file_name {
            "blocks.bmp" => {
                let file = &mut row["files"][index];
                let mut bytes = STANDARD.decode(file["bytes"].as_str().unwrap()).unwrap();
                bytes[1] = b'N';
                file["bytes"] = json!(STANDARD.encode(bytes));
            }
            "packed.zip" => row["files"][index]["name"] = json!("passed.zip"),
            _ => row["key"] = json!(["2", "none"]),
        }
        attachments::refresh_hashes(&mut row);
        let extra: Sha256Digest =
            serde_json::from_value(row["files"][index]["rowSha256"].clone()).unwrap();
        let mut expected = [(missing, 1, 0), (extra, 0, 1)];
        expected.sort_unstable();
        let expected = expected.map(|(hash, missing, extra)| json!({
            "table": "t0001", "field": "Files", "hash": hash, "missing": missing, "extra": extra, "changed": 0
        }));
        let changed = script
            .lines()
            .map(|line| {
                if line.starts_with(sql) {
                    line.replace(before, after)
                } else {
                    line.to_owned()
                }
            })
            .collect::<Vec<_>>()
            .join("\n")
            + "\n";
        assert_ne!(script, changed, "did not apply {before}");
        fs::write(&script_path, changed).unwrap();
        let proof = super::data::verify_project(fixture.dir(), &project).unwrap();
        assert!(
            serde_json::to_value(proof.differences).unwrap() == json!(expected),
            "exact equal-count difference for {before}"
        );
    }
}

#[test]
fn sql_project_refuses_all_of_a_parent_when_one_attachment_part_is_missing() {
    let fixture = access::bundle("attachments");
    fs::remove_file(fixture.dir().join("oracle/tables/t0001-a3.jsonl")).unwrap();
    let output = Fixture::new("sentinel", b"");
    let project = output.dir().join("project");
    let report = super::data::write_project(fixture.dir(), &project).unwrap();
    assert!(!report.published);
    assert!(!project.exists());
    assert_eq!(
        serde_json::to_value(report).unwrap()["tables"][0]["reasons"],
        json!([{"code": "ACC0702", "field": "Files", "attachmentRefusal": {
            "kind": "damagedPart", "detail": "the bundle is missing attachments for t0001 field 3"
        }}])
    );
}

#[test]
fn sql_project_declines_count_only_zero_and_keeps_equal_attachment_occurrences() {
    let fixture = access::bundle("attachments");
    let manifest = fixture.dir().join(ORACLE);
    let mut oracle: Oracle = serde_json::from_slice(&fs::read(&manifest).unwrap()).unwrap();
    let old_output = Fixture::new("sentinel", b"");
    let mut old = oracle.clone();
    old.version = 1;
    for (i, suffix) in [(2, "a3"), (3, "a4")] {
        let complex = old.tables[0].fields[i].complex.as_mut().unwrap();
        complex.attachment = None;
        complex.parent_rows = Some(0);
        complex.entries = Some(0);
        fs::copy(
            fixture
                .dir()
                .join(format!("oracle/tables/t0001-{suffix}.jsonl")),
            old_output.dir().join(suffix),
        )
        .unwrap();
        fs::remove_file(
            fixture
                .dir()
                .join(format!("oracle/tables/t0001-{suffix}.jsonl")),
        )
        .unwrap();
    }
    write_oracle(fixture.dir(), &old);
    let project = old_output.dir().join("old");
    let report = super::data::write_project(fixture.dir(), &project).unwrap();
    assert!(!report.published && !project.exists());
    assert_eq!(
        report
            .count_only_attachment_fields()
            .map(|(_, field)| field)
            .collect::<Vec<_>>(),
        ["Files", "Other"]
    );
    assert_eq!(
        serde_json::to_value(report).unwrap()["tables"][0]["reasons"],
        json!([
            {"code": "ACC0702", "field": "Files"},
            {"code": "ACC0702", "field": "Other"}
        ])
    );

    let content = fs::read_to_string(old_output.dir().join("a3")).unwrap();
    let mut duplicated = String::new();
    for line in content.lines() {
        let mut row: Value = serde_json::from_str(line).unwrap();
        if row["key"] == json!(["1", "left"]) {
            let files = row["files"].as_array_mut().unwrap();
            files[1] = files[0].clone();
            attachments::refresh_hashes(&mut row);
        }
        duplicated.push_str(&row.to_string());
        duplicated.push('\n');
    }
    let complex = oracle.tables[0].fields[2].complex.as_mut().unwrap();
    complex.entries = Some(6);
    complex.attachment.as_mut().unwrap().sha256 = Sha256Digest::of(duplicated.as_bytes());
    for finding in &mut oracle.findings {
        if let FindingDetail::ComplexField { field, entries, .. } = &mut finding.detail
            && field == "Files"
        {
            *entries = 6;
        }
    }
    write_oracle(fixture.dir(), &oracle);
    fs::write(
        fixture.dir().join("oracle/tables/t0001-a3.jsonl"),
        duplicated,
    )
    .unwrap();
    fs::copy(
        old_output.dir().join("a4"),
        fixture.dir().join("oracle/tables/t0001-a4.jsonl"),
    )
    .unwrap();
    let project = old_output.dir().join("duplicate");
    let report = super::data::write_project(fixture.dir(), &project).unwrap();
    assert!(report.published);
    assert_eq!(
        serde_json::to_value(report).unwrap()["tables"][0]["attachments"][0]["rowsProved"],
        6
    );
}

#[test]
fn sql_project_snapshot_includes_every_file_and_repeats_byte_for_byte() {
    let fixture = access::bundle("synthetic1");
    let output = Fixture::new("sentinel", b"");
    let first = output.dir().join("first");
    let second = output.dir().join("second");
    let report = super::data::write_project(fixture.dir(), &first).unwrap();
    assert!(report.published);
    assert!(
        super::data::write_project(fixture.dir(), &second)
            .unwrap()
            .published
    );
    let paths = [
        "database.sqlproj",
        "Tables/t0001.sql",
        "Tables/t0002.sql",
        "Tables/t0003.sql",
        "Check/schema.sql",
        "Check/t0001.sql",
        "Check/t0002.sql",
        "Check/t0003.sql",
        "Script.PostDeployment.sql",
    ];
    assert_eq!(
        serde_json::to_value(report.counts).unwrap()["files"],
        paths.len()
    );
    let mut snapshot = String::new();
    for path in paths {
        let bytes = fs::read(first.join(path)).unwrap();
        assert_eq!(bytes, fs::read(second.join(path)).unwrap(), "{path}");
        snapshot.push_str(&format!("=== {path}\n"));
        snapshot.push_str(std::str::from_utf8(&bytes).unwrap());
    }
    assert!(snapshot.contains("SET IDENTITY_INSERT [dbo]."));
    insta::assert_snapshot!("sql_project", snapshot);
}

#[test]
fn sql_project_proof_names_changed_keys_and_counts_duplicate_rows() {
    use super::data::{verify_project, write_project};
    let fixture = access::bundle("synthetic5");
    let mut oracle = open(fixture.dir()).unwrap().oracle;
    let pair = oracle.tables.iter_mut().find(|t| t.name == "Pair").unwrap();
    let index = pair.rows.as_mut().unwrap();
    let input = fixture.dir().join("oracle").join(&index.file);
    let first = fs::read_to_string(&input).unwrap();
    let changed = first.replace("1\ttwo\t\\N", "1\ttwo\t8000000000000000");
    #[expect(clippy::disallowed_types, reason = "three synthetic fixture rows")]
    let mut lines: Vec<_> = changed
        .lines()
        .map(|line| {
            let mut row = super::Row::new();
            let cols = [
                super::rows::ColumnType::new(super::ValueType::LongInteger, None).unwrap(),
                super::rows::ColumnType::new(super::ValueType::Text, None).unwrap(),
                super::rows::ColumnType::new(super::ValueType::Double, None).unwrap(),
            ];
            let encoded = format!("{line}\n");
            super::rows::parse_row(encoded.as_bytes(), &cols, &mut row).unwrap();
            (super::rows::hash_row(&row), encoded)
        })
        .collect();
    lines.sort();
    let rows: String = lines.iter().map(|(_, line)| line.as_str()).collect();
    let hashes: String = lines.iter().map(|(hash, _)| format!("{hash}\n")).collect();
    fs::write(input, &rows).unwrap();
    fs::write(fixture.dir().join("oracle/tables/t0005.hashes"), &hashes).unwrap();
    index.sha256 = Sha256Digest::of(rows.as_bytes());
    index.hashes_sha256 = Sha256Digest::of(hashes.as_bytes());
    write_oracle(fixture.dir(), &oracle);

    let workspace = Fixture::new("sentinel", b"");
    let pairs = workspace.dir().join("pairs");
    let shelf = workspace.dir().join("shelf");
    let shelf_fixture = access::bundle("synthetic1");
    assert!(write_project(fixture.dir(), &pairs).unwrap().published);
    assert!(
        write_project(shelf_fixture.dir(), &shelf)
            .unwrap()
            .published
    );
    let handles = [(&shelf, &shelf_fixture), (&pairs, &fixture)];
    let scripts = handles
        .each_ref()
        .map(|(p, _)| fs::read_to_string(p.join("Script.PostDeployment.sql")).unwrap());
    let mut receipt = Vec::new();
    for (fixture, label, from, to, table, key, changed, missing, extra) in [
        (
            0,
            "integer lowered",
            "(1, N'North', 10, N'first');",
            "(1, N'North', 9, N'first');",
            "t0003",
            Some(json!(["1"])),
            1,
            0,
            0,
        ),
        (
            0,
            "space added",
            "(1, N'North', 10, N'first');",
            "(1, N'North ', 10, N'first');",
            "t0003",
            Some(json!(["1"])),
            1,
            0,
            0,
        ),
        (
            1,
            "negative zero lost",
            "-0E0",
            "0.0000000000000000E+000",
            "t0005",
            Some(json!(["1", "two"])),
            1,
            0,
            0,
        ),
        (
            1,
            "last digit changed",
            "1.5000000000000000E+000",
            "1.5000000000000002E+000",
            "t0005",
            Some(json!(["1", "one"])),
            1,
            0,
            0,
        ),
        (
            0,
            "null made empty",
            "(2, N'South', 4, NULL);",
            "(2, N'South', 4, N'');",
            "t0003",
            Some(json!(["2"])),
            1,
            0,
            0,
        ),
        (
            0,
            "columns swapped",
            "(1, N'North', 10, N'first');",
            "(1, N'first', 10, N'North');",
            "t0003",
            Some(json!(["1"])),
            1,
            0,
            0,
        ),
        (
            1,
            "duplicate deleted",
            "    INSERT INTO [dbo].[Loose] ([N], [S]) VALUES (7, N'same');\n",
            "",
            "t0003",
            None,
            0,
            1,
            0,
        ),
        (
            1,
            "row added",
            "    INSERT INTO [dbo].[Loose] ([N], [S]) VALUES (7, N'same');\n",
            "    INSERT INTO [dbo].[Loose] ([N], [S]) VALUES (7, N'same');\n    INSERT INTO [dbo].[Loose] ([N], [S]) VALUES (99, N'new');\n",
            "t0003",
            None,
            0,
            0,
            1,
        ),
    ] {
        let (project, source) = handles[fixture];
        let script = &scripts[fixture];
        let altered = script.replacen(from, to, 1);
        assert_ne!(script, &altered, "must mutate {from:?}");
        fs::write(project.join("Script.PostDeployment.sql"), altered).unwrap();
        let proof = verify_project(source.dir(), project).unwrap();
        let differences = serde_json::to_value(proof.differences).unwrap();
        assert_eq!(differences.as_array().unwrap().len(), 1);
        assert!(
            differences
                .as_array()
                .unwrap()
                .iter()
                .any(|d| d["table"] == table
                    && d.get("key") == key.as_ref()
                    && (key.is_some() || d["hash"].as_str().is_some())
                    && d["changed"] == changed
                    && d["missing"] == missing
                    && d["extra"] == extra),
            "{from:?}: {differences}"
        );
        println!("ACC0710 {label}: {differences}");
        receipt.push(format!("{label}: {differences}"));
    }
    insta::assert_snapshot!("ACC0710", receipt.join("\n"));
}

#[test]
fn the_manifest_must_publish_completion_before_any_payload_is_checked() {
    let mut bundle = TestBundle::new();
    bundle.remove("package.accdt");
    bundle.remove(ROWS);
    bundle.remove(ORACLE);
    assert!(matches!(bundle.open(), Err(Error::MissingOracle)));
    bundle.write(ORACLE, br#"{"complete":tru"#);
    assert!(matches!(bundle.open(), Err(Error::IncompleteOracle)));
    bundle.oracle["complete"] = json!(false);
    bundle.write_oracle();
    assert!(matches!(bundle.open(), Err(Error::IncompleteOracle)));
    bundle.oracle.as_object_mut().unwrap().remove("complete");
    bundle.write_oracle();
    assert!(matches!(bundle.open(), Err(Error::IncompleteOracle)));
}

#[test]
fn unknown_formats_versions_and_members_are_distinct_refusals() {
    let mut bundle = TestBundle::new();
    bundle.oracle["format"] = json!("planted-name");
    bundle.write_oracle();
    assert!(matches!(bundle.open(), Err(Error::UnknownFormat)));
    bundle.oracle["format"] = json!("rayfin-migrate/access-oracle");
    bundle.oracle["version"] = json!(3);
    bundle.write_oracle();
    assert!(matches!(bundle.open(), Err(Error::UnknownVersion)));
    bundle.oracle["version"] = json!(1);
    bundle.oracle["tables"][0]["fields"][0]["planted-private"] = json!("planted-value");
    bundle.write_oracle();
    let error = bundle.open().unwrap_err();
    assert!(matches!(error, Error::UnknownMember));
    assert!(!format!("{error:?} {error}").contains("planted"));
}

#[test]
#[expect(
    clippy::disallowed_types,
    reason = "synthetic finding and property arrays"
)]
fn startup_removed_round_trips_and_refuses_unknown_members() {
    let mut bundle = TestBundle::new();
    bundle.oracle["findings"] = json!([{
        "kind": "startupRemoved", "exporter": "1.0.0", "properties": ["AppIcon", "StartupForm"]
    }]);
    bundle.write_oracle();
    let read = bundle.open().expect("startupRemoved must be accepted");
    assert_eq!(
        serde_json::to_value(&read.oracle.findings).unwrap(),
        bundle.oracle["findings"]
    );

    bundle.oracle["findings"][0]["extra"] = json!(true);
    bundle.write_oracle();
    assert!(matches!(bundle.open(), Err(Error::UnknownMember)));

    let finding = bundle.oracle["findings"][0].as_object_mut().unwrap();
    finding.remove("extra");
    finding.insert("properties".into(), json!(["StartupForm", "AppIcon"]));
    bundle.write_oracle();
    assert!(matches!(bundle.open(), Err(Error::InvalidOracle)));
}

#[test]
#[expect(clippy::disallowed_types, reason = "synthetic finding array")]
fn unsupported_kinds_and_invalid_references_redact_both_error_formats() {
    const PLANTED: &str = "planted-manifest-text";
    let mut bundle = TestBundle::new();
    bundle.oracle["findings"] = json!([{ "kind": PLANTED, "exporter": "1.0.0" }]);
    bundle.write_oracle();
    let error = bundle.open().unwrap_err();
    assert!(matches!(error, Error::InvalidOracle));
    assert!(!error.to_string().contains(PLANTED));
    assert!(!format!("{error:?}").contains(PLANTED));

    bundle.oracle["findings"] = json!([]);
    bundle.oracle["tables"][0]["rows"]["file"] = json!(PLANTED);
    bundle.write_oracle();
    let error = bundle.open().unwrap_err();
    assert!(matches!(error, Error::InvalidIndex));
    assert!(!error.to_string().contains(PLANTED));
    assert!(!format!("{error:?}").contains(PLANTED));
}

#[test]
fn the_reader_refuses_unindexed_files_and_empty_folders() {
    let bundle = TestBundle::new();
    bundle.write("oracle/tables/stray.rows", b"x");
    assert!(matches!(bundle.open(), Err(Error::UnexpectedEntry)));
    bundle.remove("oracle/tables/stray.rows");
    fs::create_dir(bundle.fixture.dir().join(".work")).unwrap();
    assert!(matches!(bundle.open(), Err(Error::UnexpectedEntry)));
    fs::remove_dir(bundle.fixture.dir().join(".work")).unwrap();
    bundle.remove("export.log");
    assert!(bundle.open().is_ok());
}

#[test]
fn only_the_indexed_ordinal_can_supply_a_table_path() {
    let mut bundle = TestBundle::new();
    bundle.oracle["tables"][0]["rows"]["file"] = json!("../planted-name.rows");
    bundle.write_oracle();
    assert!(matches!(bundle.open(), Err(Error::InvalidIndex)));
    bundle.oracle["tables"][0]["id"] = json!("t0");
    bundle.write_oracle();
    assert!(matches!(bundle.open(), Err(Error::InvalidOracle)));
}

#[test]
fn the_digest_and_presence_of_each_payload_are_checked() {
    for (name, expected) in [
        ("package.accdt", BundleFile::Package),
        (
            ROWS,
            BundleFile::TableRows(serde_json::from_str(r#""t0001""#).unwrap()),
        ),
        (
            HASHES,
            BundleFile::TableHashes(serde_json::from_str(r#""t0001""#).unwrap()),
        ),
        (
            RESULTS,
            BundleFile::QueryRows(serde_json::from_str(r#""q0001""#).unwrap()),
        ),
    ] {
        let bundle = TestBundle::new();
        bundle.write(name, b"tampered");
        assert!(matches!(bundle.open(), Err(Error::DigestMismatch(file)) if file == expected));
        bundle.remove(name);
        assert!(matches!(bundle.open(), Err(Error::MissingFile(file)) if file == expected));
    }
}

#[test]
fn a_fresh_file_digest_does_not_hide_a_row_hash_or_count_difference() {
    let mut bundle = TestBundle::new();
    let data = fs::read_to_string(bundle.fixture.dir().join(ROWS)).unwrap();
    let changed = data.replacen("ab00", "ab01", 1);
    bundle.write(ROWS, &changed);
    bundle.oracle["tables"][0]["rows"]["sha256"] = json!(Sha256Digest::of(changed.as_bytes()));
    bundle.write_oracle();
    assert!(
        matches!(bundle.open(), Err(Error::RowHash { table, line: 1 }) if table.ordinal() == 1)
    );
    bundle.oracle["tables"][0]["rows"]["count"] = json!(1);
    bundle.write(ROWS, &data);
    bundle.oracle["tables"][0]["rows"]["sha256"] = json!(Sha256Digest::of(data.as_bytes()));
    bundle.write_oracle();
    assert!(matches!(
        bundle.open(),
        Err(Error::RowCount {
            file: BundleFile::TableRows(_),
            line: 2
        })
    ));
}

#[test]
fn invalid_cells_and_unsorted_table_rows_are_refused_by_line() {
    let mut bundle = TestBundle::new();
    let row = fs::read_to_string(bundle.fixture.dir().join(ROWS)).unwrap();
    let invalid = row.replacen("ab00", "AB00", 1);
    bundle.write(ROWS, &invalid);
    bundle.oracle["tables"][0]["rows"]["sha256"] = json!(Sha256Digest::of(invalid.as_bytes()));
    bundle.write_oracle();
    assert!(matches!(
        bundle.open(),
        Err(Error::InvalidCell {
            file: BundleFile::TableRows(_),
            line: 1,
            column: 2,
        })
    ));

    let bytes = expected_row_bytes();
    let mut different = bytes.clone();
    let start = different
        .windows(2)
        .position(|pair| pair == [0xab, 0])
        .unwrap();
    different[start + 1] = 0xfe;
    let row = row.lines().next().unwrap();
    let changed = row.replace("ab00", "abfe");
    let mut pairs = [
        (Sha256Digest::of(&bytes), row.to_owned()),
        (Sha256Digest::of(&different), changed),
    ];
    pairs.sort_unstable_by_key(|pair| std::cmp::Reverse(pair.0));
    #[expect(clippy::disallowed_types, reason = "synthetic rows text")]
    let lines = pairs
        .iter()
        .map(|(_, line)| format!("{line}\n"))
        .collect::<String>();
    #[expect(clippy::disallowed_types, reason = "synthetic hashes text")]
    let hashes = pairs
        .iter()
        .map(|(hash, _)| format!("{hash}\n"))
        .collect::<String>();
    bundle.write(ROWS, &lines);
    bundle.write(HASHES, &hashes);
    bundle.oracle["tables"][0]["rows"]["sha256"] = json!(Sha256Digest::of(lines.as_bytes()));
    bundle.oracle["tables"][0]["rows"]["hashesSha256"] = json!(Sha256Digest::of(hashes.as_bytes()));
    bundle.write_oracle();
    assert!(matches!(bundle.open(), Err(Error::RowHash { line: 2, .. })));
}

#[test]
fn matching_hashes_do_not_make_a_noncanonical_typed_cell_valid() {
    let mut bundle = TestBundle::new();
    for (code, kind, scale, valid, invalid) in [
        (1, "yesNo", None, "0", "2"),
        (1, "yesNo", None, "1", r"\N"),
        (2, "byte", None, "255", "256"),
        (2, "byte", None, "0", "-1"),
        (3, "integer", None, "-32768", "-32769"),
        (4, "longInteger", None, "2147483647", "2147483648"),
        (4, "longInteger", None, "1", "+1"),
        (
            16,
            "largeNumber",
            None,
            "-9223372036854775808",
            "-9223372036854775809",
        ),
        (5, "currency", None, "-12.0000", "-12.000"),
        (20, "decimal", Some(2), "0.04", "0.004"),
        (20, "decimal", Some(0), "17", "17.0"),
        (6, "single", None, "7FC00000", "7fc00000"),
        (7, "double", None, "8000000000000000", "80000000"),
        (
            8,
            "dateTime",
            None,
            "2000-02-29T23:59:59.001",
            "1900-02-29T23:59:59.001",
        ),
        (
            8,
            "dateTime",
            None,
            "0100-01-01T00:00:00.001",
            "0100-01-01T24:00:00.001",
        ),
        (
            15,
            "guid",
            None,
            "00000000-0000-0000-0000-0000000000ab",
            "00000000-0000-0000-0000-0000000000AB",
        ),
    ] {
        let mut typed = field("Planted field name", code, Some(kind), true);
        typed["scale"] = json!(scale);
        typed["precision"] = json!(scale.map(|_| 28));
        #[expect(clippy::disallowed_types, reason = "synthetic table fields")]
        let fields = json!([field("First", 10, Some("text"), true), typed]);
        bundle.oracle["tables"][0]["fields"] = fields;
        for (value, accept) in [(valid, true), (invalid, false)] {
            let rows = format!("x\t{value}\n");
            let mut canonical = [2, 0, 0, 0, 0, 0, 0, 0, 2, b'x', 0].to_vec();
            if value == r"\N" {
                canonical.push(0);
            } else {
                canonical.push(2);
                canonical.extend_from_slice(&(value.len() as u64 * 2).to_be_bytes());
                for unit in value.encode_utf16() {
                    canonical.extend_from_slice(&unit.to_le_bytes());
                }
            }
            let hashes = hashes(&canonical, 1);
            bundle.write(ROWS, &rows);
            bundle.write(HASHES, &hashes);
            bundle.oracle["tables"][0]["rows"] = json!({
                "count": 1, "file": "tables/t0001.rows", "sha256": Sha256Digest::of(rows.as_bytes()),
                "hashesSha256": Sha256Digest::of(&hashes),
            });
            bundle.write_oracle();
            if accept {
                bundle.open().unwrap();
            } else {
                let error = bundle.open().unwrap_err();
                assert!(matches!(error, Error::InvalidCell {
                    file: BundleFile::TableRows(id), line: 1, column: 2,
                } if id.ordinal() == 1));
                assert_eq!(
                    error.to_string(),
                    "invalid canonical cell in rows for t0001, line 1, column 2"
                );
            }
        }
    }
}

#[test]
fn query_cells_are_checked_using_the_result_columns() {
    let mut bundle = TestBundle::new();
    let result = &mut bundle.oracle["queries"][0]["result"];
    let rows = b"1.50\nplanted-value\n";
    #[expect(clippy::disallowed_types, reason = "synthetic result columns")]
    let columns = json!([{"name": "Amount", "typeCode": 20, "type": "decimal", "scale": 2}]);
    result["columns"] = columns;
    result["sha256"] = json!(Sha256Digest::of(rows));
    bundle.write(RESULTS, rows);
    bundle.write_oracle();
    let error = bundle.open().unwrap_err();
    assert!(matches!(
        error,
        Error::InvalidCell {
            file: BundleFile::QueryRows(_),
            line: 2,
            column: 1
        }
    ));
    assert!(!format!("{error:?} {error}").contains("planted-value"));
}

#[test]
fn text_files_cannot_begin_with_a_utf8_mark() {
    let bundle = TestBundle::new();
    for (name, expected) in [
        (ORACLE, BundleFile::Oracle),
        (
            ROWS,
            BundleFile::TableRows(serde_json::from_str(r#""t0001""#).unwrap()),
        ),
    ] {
        let original = fs::read(bundle.fixture.dir().join(name)).unwrap();
        bundle.write(name, [b"\xef\xbb\xbf", original.as_slice()].concat());
        assert!(matches!(bundle.open(), Err(Error::ByteOrderMark(file)) if file == expected));
        bundle.write(name, original);
    }
}

#[test]
fn nullable_members_are_required_and_findings_respect_their_kind() {
    let mut bundle = TestBundle::new();
    bundle.oracle["tables"][0]
        .as_object_mut()
        .unwrap()
        .remove("hidden");
    bundle.write_oracle();
    assert!(matches!(bundle.open(), Err(Error::InvalidOracle)));
    bundle.oracle["tables"][0]["hidden"] = Value::Null;
    #[expect(clippy::disallowed_types, reason = "synthetic finding list")]
    let findings = json!([{
        "kind": "queryNotRun", "exporter": "1.0.0", "query": "q0001",
        "reason": "parameters", "error": 3167,
    }]);
    bundle.oracle["findings"] = findings;
    bundle.write_oracle();
    assert!(matches!(bundle.open(), Err(Error::UnknownMember)));
    bundle.oracle["findings"][0]["reason"] = json!("failed");
    bundle.oracle["findings"][0]["cause"] = json!("engineError");
    bundle.oracle["queries"][0]["parameters"] = Value::Null;
    bundle.write_oracle();
    assert!(matches!(bundle.open(), Err(Error::InvalidOracle)));
    bundle.oracle["queries"][0]["result"] = Value::Null;
    bundle.remove(RESULTS);
    fs::remove_dir(bundle.fixture.dir().join("oracle/queries")).unwrap();
    bundle.write_oracle();
    let read = bundle.open().unwrap();
    assert!(read.oracle.queries[0].parameters.is_none());
    assert!(matches!(
        read.oracle.findings[0].detail,
        FindingDetail::QueryNotRun {
            reason: QueryNotRunReason::Failed {
                failure: ReadFailure::EngineError { error: 3167 }
            },
            ..
        }
    ));
    assert_eq!(
        serde_json::to_string(&read.oracle.findings[0]).unwrap(),
        r#"{"kind":"queryNotRun","exporter":"1.0.0","query":"q0001","reason":"failed","cause":"engineError","error":3167}"#
    );
    bundle.oracle["findings"][0]["error"] = Value::Null;
    bundle.write_oracle();
    assert!(matches!(bundle.open(), Err(Error::InvalidOracle)));
    bundle.oracle["findings"][0]["cause"] = json!("emptyHandOver");
    bundle.write_oracle();
    assert!(matches!(
        bundle.open().unwrap().oracle.findings[0].detail,
        FindingDetail::QueryNotRun {
            reason: QueryNotRunReason::Failed {
                failure: ReadFailure::EmptyHandOver
            },
            ..
        }
    ));
    bundle.oracle["findings"][0]
        .as_object_mut()
        .unwrap()
        .remove("error");
    bundle.write_oracle();
    assert!(matches!(bundle.open(), Err(Error::InvalidOracle)));
}

#[test]
fn an_unreadable_complex_count_and_description_are_not_made_up() {
    let mut bundle = TestBundle::new();
    let complex = &mut bundle.oracle["tables"][0]["fields"][3]["complex"];
    complex["parentRows"] = Value::Null;
    bundle.write_oracle();
    assert!(matches!(bundle.open(), Err(Error::InvalidOracle)));
    bundle.oracle["tables"][0]["fields"][3]["complex"]["entries"] = Value::Null;
    bundle.oracle["tables"][0]["rows"] = Value::Null;
    bundle.remove(ROWS);
    bundle.remove(HASHES);
    fs::remove_dir(bundle.fixture.dir().join("oracle/tables")).unwrap();
    bundle.oracle["queries"][0]["result"] = Value::Null;
    bundle.remove(RESULTS);
    fs::remove_dir(bundle.fixture.dir().join("oracle/queries")).unwrap();
    #[expect(clippy::disallowed_types, reason = "synthetic finding list")]
    let findings = json!([
        {"kind": "readFailed", "exporter": "1.0.0", "name": "Unreadable", "objectKind": "query", "cause": "engineError", "error": 3167},
        {"kind": "readFailed", "exporter": "1.0.0", "table": "t0001", "cause": "nullCountDisagrees", "error": null},
        {"kind": "sourceRedacted", "exporter": "1.0.0", "query": "q0001", "count": 1},
    ]);
    bundle.oracle["findings"] = findings;
    bundle.write_oracle();
    let read = bundle.open().unwrap();
    assert!(matches!(
        &read.oracle.findings[0].detail,
        FindingDetail::ReadFailed {
            object: ReadFailureObject::Description { name, object_kind: ObjectKind::Query },
            failure: ReadFailure::EngineError { error: 3167 },
        } if name == "Unreadable"
    ));
    assert_eq!(
        serde_json::to_string(&read.oracle.findings).unwrap(),
        concat!(
            r#"[{"kind":"readFailed","exporter":"1.0.0","name":"Unreadable","objectKind":"query","cause":"engineError","error":3167},"#,
            r#"{"kind":"readFailed","exporter":"1.0.0","table":"t0001","cause":"nullCountDisagrees","error":null},"#,
            r#"{"kind":"sourceRedacted","exporter":"1.0.0","query":"q0001","count":1}]"#,
        )
    );
    bundle.oracle["findings"][1]["query"] = json!("q0001");
    bundle.write_oracle();
    assert!(matches!(bundle.open(), Err(Error::UnknownMember)));
}

#[test]
#[expect(clippy::disallowed_types, reason = "synthetic failure arrays")]
fn failure_causes_require_their_own_error_value() {
    let mut bundle = TestBundle::new();
    bundle.oracle["tables"][0]["rows"] = Value::Null;
    bundle.oracle["queries"][0]["result"] = Value::Null;
    for file in [ROWS, HASHES, RESULTS] {
        bundle.remove(file);
    }
    for dir in ["oracle/tables", "oracle/queries"] {
        fs::remove_dir(bundle.fixture.dir().join(dir)).unwrap();
    }
    for shape in [
        json!({"kind": "readFailed", "exporter": "1.0.0", "table": "t0001"}),
        json!({"kind": "queryNotRun", "exporter": "1.0.0", "query": "q0001", "reason": "failed"}),
    ] {
        for (cause, error, allowed) in [
            ("engineError", json!(3167), true),
            ("engineError", Value::Null, false),
            ("emptyHandOver", Value::Null, true),
            ("emptyHandOver", json!(3167), false),
            ("nullCountDisagrees", Value::Null, true),
            ("nullCountDisagrees", json!(3167), false),
            ("notACause", Value::Null, false),
        ] {
            let mut finding = shape.clone();
            finding["cause"] = json!(cause);
            finding["error"] = error;
            bundle.oracle["findings"] = json!([finding]);
            bundle.write_oracle();
            let result = bundle.open();
            assert!(
                if allowed {
                    result.is_ok()
                } else {
                    matches!(result, Err(Error::InvalidOracle))
                },
                "{cause}, allowed={allowed}"
            );
        }
        bundle.oracle["findings"][0] = shape;
        bundle.oracle["findings"][0]["cause"] = json!("nullCountDisagrees");
        bundle.write_oracle();
        assert!(matches!(bundle.open(), Err(Error::InvalidOracle)));
    }
}

#[test]
fn omitted_result_and_row_sizes_have_distinct_closed_findings() {
    let findings = [
        r#"{"kind":"resultTooLarge","exporter":"1.0.0","query":"q0001","count":null,"limit":1000000}"#,
        r#"{"kind":"rowTooLarge","exporter":"1.0.0","table":"t0001","count":1,"bytes":4194305,"limit":4194304}"#,
        r#"{"kind":"valueTooLarge","exporter":"1.0.0","query":"q0002","column":1,"count":3,"bytes":1048577,"limit":1048576}"#,
    ];
    for input in findings {
        let finding: rfm_access::bundle::Finding = serde_json::from_str(input).unwrap();
        assert_eq!(serde_json::to_string(&finding).unwrap(), input);
    }
    let absent_count = findings[0].replace(r#""count":null,"#, "");
    assert!(serde_json::from_str::<rfm_access::bundle::Finding>(&absent_count).is_err());
    let zero_column = findings[2].replace(r#""column":1"#, r#""column":0"#);
    assert!(serde_json::from_str::<rfm_access::bundle::Finding>(&zero_column).is_err());
}

#[test]
fn oracle_strings_refuse_escaped_unpaired_surrogates() {
    let bundle = TestBundle::new();
    let input = serde_json::to_string(&bundle.oracle)
        .unwrap()
        .replace("\"Invented\"", r#""\uD800\u0000""#);
    bundle.write(ORACLE, input);
    assert!(matches!(bundle.open(), Err(Error::InvalidOracle)));
}

#[test]
fn the_canonical_manifest_round_trips_byte_for_byte() {
    let package = TwbxBuilder::new()
        .file("template/template.xml", TEMPLATE_XML)
        .build();
    let fixture = Fixture::new("package.accdt", &package);
    let documented = include_str!("../../export/README.md").replace("\r\n", "\n");
    let (_, after_fence) = documented.split_once("```json\n").unwrap();
    let (example, _) = after_fence.split_once("```\n").unwrap();
    let input = example
        .replacen(
            "\"package\": {\n    \"bytes\": 0,\n    \"sha256\": \"e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855\"",
            &format!(
                "\"package\": {{\n    \"bytes\": {},\n    \"sha256\": \"{}\"",
                package.len(),
                Sha256Digest::of(&package)
            ),
            1,
        )
        .replacen(
            "\"forms\": [],",
            concat!(
                "\"forms\": [\n    ",
                r#""\"\\\b\f\n\r\t\u0000\u000b\u001f café 😀","#,
                "\n    \"One more form\"\n  ],",
            ),
            1,
        );
    for name in [ROWS, HASHES, RESULTS] {
        let path = fixture.dir().join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, b"").unwrap();
    }
    fs::write(fixture.dir().join(ORACLE), &input).unwrap();
    let bundle = visit_rows(fixture.dir(), &Limits::default(), |_, _| {
        panic!("an empty bundle must not emit a row");
    })
    .unwrap();
    let serialized = serde_json::to_string_pretty(&bundle.oracle).unwrap() + "\n";
    assert_eq!(serialized.as_bytes(), input.as_bytes());
}

#[test]
#[expect(clippy::disallowed_types, reason = "synthetic document name arrays")]
fn a_complete_manifest_requires_canonical_bytes_and_utf16_order() {
    let mut bundle = TestBundle::new();
    bundle.oracle["forms"] = json!(["\u{10000}", "\u{e000}"]);
    bundle.write_oracle();
    assert!(bundle.open().is_ok());
    let actual = fs::read(bundle.fixture.dir().join(ORACLE)).unwrap();
    bundle.write(ORACLE, actual.strip_suffix(b"\n").unwrap());
    assert!(matches!(bundle.open(), Err(Error::NonCanonicalOracle)));
    bundle.oracle["forms"] = json!(["\u{e000}", "\u{10000}"]);
    bundle.write_oracle();
    assert!(matches!(bundle.open(), Err(Error::NonCanonicalOracle)));
}

#[test]
#[expect(
    clippy::disallowed_types,
    reason = "synthetic relationship and finding arrays"
)]
fn references_resolve_to_declared_objects_and_fields() {
    let mut bundle = TestBundle::new();
    bundle.oracle["relationships"] = json!([{
        "name": "Invented relation", "table": "Invented", "foreignTable": "Invented",
        "fields": [{"name": "Leading", "foreignName": "NotNull"}], "attributes": 0,
        "enforced": true, "cascadeUpdate": false, "cascadeDelete": false,
    }]);
    bundle.write_oracle();
    assert!(bundle.open().is_ok());
    bundle.oracle["relationships"][0]["fields"][0]["foreignName"] = json!("Absent");
    bundle.write_oracle();
    assert!(matches!(bundle.open(), Err(Error::InvalidReference)));
    bundle.oracle["relationships"][0]["fields"][0]["foreignName"] = json!("NotNull");
    bundle.oracle["findings"] = json!([{
        "kind": "sourceRedacted", "exporter": "1.0.0", "query": "q0002", "count": 1,
    }]);
    bundle.write_oracle();
    assert!(matches!(bundle.open(), Err(Error::InvalidReference)));
}

#[test]
#[expect(clippy::disallowed_types, reason = "synthetic query parameter arrays")]
fn only_eligible_queries_can_index_results() {
    let mut bundle = TestBundle::new();
    bundle.oracle["queries"][0]["parameters"] = json!([{
        "name": "Argument", "typeCode": 4, "type": "longInteger",
    }]);
    bundle.write_oracle();
    assert!(matches!(bundle.open(), Err(Error::InvalidOracle)));
    bundle.oracle["queries"][0]["parameters"] = json!([]);
    bundle.oracle["queries"][0]["kind"] = json!("append");
    bundle.oracle["queries"][0]["typeCode"] = json!(64);
    bundle.write_oracle();
    assert!(matches!(bundle.open(), Err(Error::InvalidOracle)));
    bundle.oracle["queries"][0]["kind"] = json!("crosstab");
    bundle.oracle["queries"][0]["typeCode"] = json!(16);
    let sql = "TRANSFORM Count(*) SELECT [Units] FROM [Invented] GROUP BY [Units] PIVOT [Units]";
    bundle.oracle["queries"][0]["sql"] = json!(sql);
    bundle.write_oracle();
    assert!(matches!(bundle.open(), Err(Error::InvalidOracle)));
    bundle.oracle["queries"][0]["sql"] = json!(format!("{sql} IN ('first', 'second');"));
    bundle.write_oracle();
    assert!(bundle.open().is_ok());
}

#[test]
fn package_bytes_are_subject_to_the_payload_limit() {
    let bundle = TestBundle::new();
    let limits = Limits {
        max_payload_bytes: 0,
        ..Limits::default()
    };
    assert!(matches!(
        open_with(bundle.fixture.dir(), &limits),
        Err(Error::ByteLimit(BundleFile::Package))
    ));
}

#[test]
fn manifest_byte_policy_and_v1_per_file_rows_are_inclusive() {
    let mut bundle = TestBundle::new();
    let mut limits = Limits {
        max_oracle_bytes: fs::metadata(bundle.fixture.dir().join(ORACLE))
            .unwrap()
            .len(),
        ..Limits::default()
    };
    assert!(open_with(bundle.fixture.dir(), &limits).is_ok());
    limits.max_oracle_bytes -= 1;
    assert!(matches!(
        open_with(bundle.fixture.dir(), &limits),
        Err(Error::ByteLimit(BundleFile::Oracle))
    ));
    limits.max_oracle_bytes = Limits::default().max_oracle_bytes;
    bundle.oracle["tables"][0]["rows"]["count"] = json!(1_000_000);
    bundle.write_oracle();
    assert!(matches!(
        open_with(bundle.fixture.dir(), &limits),
        Err(Error::RowCount {
            file: BundleFile::TableRows(_),
            line: 3,
        })
    ));
    bundle.oracle["tables"][0]["rows"]["count"] = json!(1_000_001);
    bundle.write_oracle();
    assert!(matches!(
        open_with(bundle.fixture.dir(), &limits),
        Err(Error::RowLimit(BundleFile::TableRows(_)))
    ));
}

#[test]
fn checked_payload_files_share_the_configured_byte_limit() {
    let bundle = TestBundle::new();
    let dir = bundle.fixture.dir();
    let payload = ["package.accdt", ROWS, HASHES, RESULTS]
        .into_iter()
        .map(|file| fs::metadata(dir.join(file)).unwrap().len())
        .sum();
    let mut limits = Limits {
        max_payload_bytes: payload,
        ..Limits::default()
    };
    assert!(open_with(dir, &limits).is_ok());
    limits.max_payload_bytes -= 1;
    assert!(matches!(
        open_with(dir, &limits),
        Err(Error::ByteLimit(BundleFile::QueryRows(_)))
    ));
}

#[test]
fn a_streamed_row_can_span_buffers_but_not_exceed_the_encoded_limit() {
    let mut bundle = TestBundle::new();
    let result = &mut bundle.oracle["queries"][0]["result"];
    let column = result["columns"][0].clone();
    result["columns"] = json!(["One", "Two", "Three", "Four"].map(|name| {
        let mut column = column.clone();
        column["name"] = json!(name);
        column
    }));
    result["count"] = json!(1);
    let cell_limit = 1024 * 1024;
    let mut row = vec![b'a'; 4 * cell_limit];
    for column in 0..3 {
        row[(column + 1) * cell_limit + column] = b'\t';
    }
    *row.last_mut().unwrap() = b'\n';
    bundle.oracle["queries"][0]["result"]["sha256"] = json!(Sha256Digest::of(&row));
    bundle.write(RESULTS, &row);
    bundle.write_oracle();
    let mut results = 0;
    visit_rows(bundle.fixture.dir(), &Limits::default(), |source, cells| {
        if matches!(source, RowSource::Query(_)) {
            assert_eq!(cells.len(), 4);
            assert!(matches!(&cells[0], Cell::Text(units) if units.len() == cell_limit));
            results += 1;
        }
    })
    .unwrap();
    assert_eq!(results, 1);

    *row.last_mut().unwrap() = b'a';
    row.push(b'\n');
    bundle.oracle["queries"][0]["result"]["sha256"] = json!(Sha256Digest::of(&row));
    bundle.write(RESULTS, &row);
    bundle.write_oracle();
    assert!(matches!(
        bundle.open(),
        Err(Error::RowLimit(BundleFile::QueryRows(_)))
    ));
}
