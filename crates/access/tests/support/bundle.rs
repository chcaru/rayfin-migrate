//! Version 1 bundles built in memory, without Access or a database engine.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test helpers may panic"
)]

use std::fs;

use rfm_access::bundle::{
    Bundle, BundleFile, Cell, Error, FindingDetail, Limits, ObjectKind, Oracle, QueryNotRunReason,
    ReadFailure, ReadFailureObject, RowSource, Sha256Digest, open, open_with, visit_rows,
};
use rfm_testkit::{Fixture, TwbxBuilder, access::TEMPLATE_XML};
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
    bundle.oracle["version"] = json!(2);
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
