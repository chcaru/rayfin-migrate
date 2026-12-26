//! End-to-end tests of `rayfin-migrate access`: the JSON on stdout, the exit codes and the
//! messages on stderr.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test helpers may panic"
)]

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;
use std::process::{Command, Output};

use rfm_access::bundle::{Oracle, Sha256Digest};
use rfm_access::{PartKind, codes};
use rfm_ir::{DiagnosticCode, Severity};
use rfm_testkit::access::{TEMPLATE_XML, bundle, connection_package, fixture, template_package};
use rfm_testkit::{Fixture, TwbxBuilder};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};

const QUERY_PART: &str = "template/database/objects/queryRemote.txt";
const SYNTHETIC_2: &str = include_str!("../../access/tests/expected/synthetic2.json");
const FORMS_ENGINE: &[u8] = include_bytes!("../../testkit/fixtures/access/forms/engine.json");

fn count_files(dir: &Path) -> u64 {
    fs::read_dir(dir)
        .unwrap()
        .map(|entry| {
            let entry = entry.unwrap();
            if entry.file_type().unwrap().is_dir() {
                count_files(&entry.path())
            } else {
                1
            }
        })
        .sum()
}

fn data(bundle: &Path, out: &Path, summary: bool) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_rayfin-migrate"));
    command
        .args(["access", "data"])
        .arg(bundle)
        .arg("--out")
        .arg(out);
    if summary {
        command.arg("--summary");
    }
    command.output().unwrap()
}

fn datasheet(source: &Path, table: &str, field: &str, out: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_rayfin-migrate"))
        .args(["access", "datasheet"])
        .arg(source)
        .args(["--table", table, "--field", field, "--out"])
        .arg(out)
        .output()
        .unwrap()
}

fn datasheet_refusal(source: &Path, field: &str, code: &str) {
    let workspace = Fixture::new("sentinel", b"");
    let out = workspace.dir().join("page");
    let output = datasheet(source, "t0001", field, &out);
    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    assert_eq!(
        serde_json::from_slice::<Value>(&output.stdout).unwrap(),
        json!({"byCode": {(code): 1}})
    );
    assert!(
        stderr(&output).starts_with(&format!("error: {code}:")),
        "{}",
        stderr(&output)
    );
    assert_eq!(fs::read_dir(workspace.dir()).unwrap().count(), 1);
}

#[test]
fn forms_sources_sidecar_does_not_change_bundle_readers() {
    fn files(dir: &Path) -> Vec<(String, Vec<u8>)> {
        let mut files = fs::read_dir(dir)
            .unwrap()
            .flat_map(|entry| {
                let entry = entry.unwrap();
                let name = entry.file_name().into_string().unwrap();
                if entry.file_type().unwrap().is_dir() {
                    files(&entry.path())
                        .into_iter()
                        .map(|(child, bytes)| (format!("{name}/{child}"), bytes))
                        .collect()
                } else {
                    vec![(name, fs::read(entry.path()).unwrap())]
                }
            })
            .collect::<Vec<_>>();
        files.sort();
        files
    }

    let source = bundle("synthetic4");
    fs::write(source.dir().join("export.log"), b"Invented export log.\n").unwrap();
    let workspace = Fixture::new("sentinel", b"");
    let run = |prefix| {
        let dir = workspace.dir().join(prefix);
        fs::create_dir(&dir).unwrap();
        let project = dir.join("project");
        let page = dir.join("page");
        let commands = [
            ("inventory", inventory(source.dir(), false)),
            ("data", data(source.dir(), &project, false)),
            ("datasheet", datasheet(source.dir(), "t0001", "2", &page)),
        ];
        let reports = commands.map(|(command, output)| {
            assert!(
                output.status.success(),
                "{prefix}/{command}: {}",
                stderr(&output)
            );
            (output.stdout, output.stderr)
        });
        (reports, files(&dir))
    };
    let before = run("before");
    let sidecar = source.dir().join("forms-sources.json");
    fs::write(&sidecar, FORMS_ENGINE).unwrap();
    assert_eq!(run("with-sidecar"), before);

    fs::remove_file(&sidecar).unwrap();
    fs::create_dir(&sidecar).unwrap();
    let rejected = inventory(source.dir(), false);
    assert!(!rejected.status.success());
    assert!(stderr(&rejected).contains("unexpected file or directory"));
    fs::remove_dir(&sidecar).unwrap();
    fs::write(source.dir().join("another.json"), b"{}").unwrap();
    let rejected = inventory(source.dir(), false);
    assert!(!rejected.status.success());
    assert!(stderr(&rejected).contains("unexpected file or directory"));
}

#[test]
fn datasheet_writes_plan_coverage_and_exported_rows() {
    let source = bundle("synthetic4");
    let workspace = Fixture::new("sentinel", b"");
    let out = workspace.dir().join("page");
    fs::create_dir(&out).unwrap();
    let output = datasheet(source.dir(), "t0001", "2", &out);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert!(output.stderr.is_empty());
    assert_eq!(
        serde_json::from_slice::<Value>(&output.stdout).unwrap(),
        json!({"columns": 2, "pages": 1, "rows": 2})
    );
    assert_eq!(count_files(&out), 3);
    let plan =
        |file: &str| serde_json::from_slice::<Value>(&fs::read(out.join(file)).unwrap()).unwrap();
    let input = plan("data-app-input.json");
    assert_eq!(input["version"], 2);
    assert_eq!(
        input["forms"][0]["permissions"],
        json!({"edits":false,"additions":false,"deletions":false})
    );
    assert_eq!(plan("coverage.json")["selectedOrdinals"], json!([1, 2]));
    assert_eq!(
        plan("engine.json")["entities"]["t0001"]["rows"],
        json!([
            [{"kind":"number","decimal":"1","scale":0},{"kind":"text","value":"Blue"}],
            [{"kind":"number","decimal":"2","scale":0},{"kind":"text","value":"Green"}],
        ])
    );
    assert_eq!(
        datasheet(source.dir(), "t0001", "2", &out).status.code(),
        Some(1)
    );
    datasheet_refusal(source.dir(), "1", "ACC0621");

    let empty = bundle("synthetic6");
    let planned = datasheet(empty.dir(), "t0001", "2", &workspace.dir().join("empty"));
    assert_eq!(planned.status.code(), Some(0), "{}", stderr(&planned));
    assert_eq!(
        serde_json::from_slice::<Value>(&planned.stdout).unwrap(),
        json!({"columns": 2, "pages": 1, "rows": 0})
    );
}

#[test]
fn datasheet_refuses_an_undescribed_table_elsewhere_in_the_export() {
    use rfm_access::bundle::{Finding, FindingDetail, ObjectKind, ReadFailure, ReadFailureObject};

    let source = bundle("synthetic3");
    let mut oracle = rfm_access::bundle::open(source.dir()).unwrap().oracle;
    let table = oracle.tables.pop().unwrap();
    let part = source.dir().join("oracle").join(table.rows.unwrap().file);
    fs::remove_file(part.with_extension("hashes")).unwrap();
    fs::remove_file(part).unwrap();
    oracle.findings.insert(
        2,
        Finding {
            exporter: oracle.exporter.clone(),
            detail: FindingDetail::ReadFailed {
                object: ReadFailureObject::Description {
                    name: table.name,
                    object_kind: ObjectKind::Table,
                },
                failure: ReadFailure::EngineError { error: 3167 },
            },
        },
    );
    save_access_oracle(source.dir(), &oracle);
    datasheet_refusal(source.dir(), "6", "ACC0623");
}

#[test]
fn datasheet_refuses_failed_query_proof_even_when_table_rows_match() {
    let source = bundle("synthetic3");
    let mut oracle = rfm_access::bundle::open(source.dir()).unwrap().oracle;
    let index = oracle.queries[0].result.as_mut().unwrap();
    let path = source.dir().join("oracle").join(&index.file);
    let rows = fs::read_to_string(&path).unwrap();
    let (first, rest) = rows.split_once('\n').unwrap();
    let (key, price) = first.split_once('\t').unwrap();
    assert_ne!(price, "999.0000");
    let altered = format!("{key}\t999.0000\n{rest}");
    index.sha256 = Sha256Digest::of(altered.as_bytes());
    fs::write(path, altered).unwrap();
    save_access_oracle(source.dir(), &oracle);
    datasheet_refusal(source.dir(), "6", "ACC0718");
}

#[test]
fn datasheet_reports_table_row_proof_failure() {
    let source = bundle_with_table_proof_difference();
    datasheet_refusal(source.dir(), "3", "ACC0710");
}

#[test]
fn datasheet_reports_inventory_disagreement() {
    let source = bundle_with_inventory_disagreement();
    datasheet_refusal(source.dir(), "3", "ACC0806");
}

#[test]
fn data_carries_the_fixture_tables_exactly_or_lists_every_refusal() {
    let fixtures: [&[(&str, u64, bool)]; 6] = [
        &[("Item", 3, true), ("ItemTag", 2, true), ("Shelf", 2, true)],
        &[
            ("Item", 0, false),
            ("ItemTag", 2, true),
            ("Kind", 1, true),
            ("Shelf", 2, true),
        ],
        &[("Order Details", 2, true), ("Tbl_x0020_Odd", 0, true)],
        &[("Crate", 2, true), ("Parcel", 3, true)],
        &[
            ("Edge", 28, false),
            ("ImplicitDecimal", 0, false),
            ("Loose", 3, true),
            ("NonFinite", 3, false),
            ("Pair", 3, true),
        ],
        &[("Thing", 0, true)],
    ];
    let mut totals = [0; 9];
    let mut refusals = BTreeMap::<String, Vec<String>>::new();
    let mut query_refusals = Vec::new();
    for (i, expected) in fixtures.iter().enumerate() {
        let name = format!("synthetic{}", i + 1);
        let source = bundle(&name);
        let workspace = Fixture::new("sentinel", b"");
        let out = workspace.dir().join("project");
        let output = data(source.dir(), &out, false);
        assert!(output.status.success(), "{}", stderr(&output));
        if i == 1 {
            assert_eq!(
                stderr(&output).trim(),
                "ACC0702: t0001 attachment field \"Files\" is count-only; re-export the bundle."
            );
        } else {
            assert!(output.stderr.is_empty(), "{}", stderr(&output));
        }
        assert!(output.stdout.ends_with(b"\n"));
        let shown: Value = serde_json::from_slice(&output.stdout).unwrap();
        if i == 1 {
            assert!(
                shown["tables"][0]["reasons"]
                    .as_array()
                    .unwrap()
                    .contains(&json!({"code": "ACC0702", "field": "Files"})),
                "the legacy JSON must keep its original field reason"
            );
        }
        assert_eq!(shown["published"], true);
        assert_eq!(
            fs::read_dir(workspace.dir()).unwrap().count(),
            2,
            "{name}: staging remains"
        );
        let tables = shown["tables"].as_array().unwrap();
        assert_eq!(tables.len(), expected.len(), "{name}");
        for (i, (table, &(table_name, rows, carried))) in tables.iter().zip(*expected).enumerate() {
            let id = format!("t{:04}", i + 1);
            assert_eq!(table["id"], id);
            assert_eq!(table["name"], table_name);
            assert_eq!(table["carried"], carried);
            assert_eq!(table["rows"], rows);
            assert_eq!(table["rowsProved"], if carried { rows } else { 0 });
            let actual = table["reasons"].as_array().unwrap();
            assert_eq!(actual.is_empty(), carried);
            for reason in actual {
                let code = reason["code"].as_str().unwrap();
                let field = reason["field"].as_str().unwrap_or("-");
                refusals
                    .entry(code.to_owned())
                    .or_default()
                    .push(format!("{name} {table_name}.{field}"));
            }
            assert_eq!(
                out.join("Tables").join(format!("{id}.sql")).exists(),
                carried
            );
            assert_eq!(
                out.join("Check").join(format!("{id}.sql")).exists(),
                carried
            );
            println!(
                "{name} {table_name}: carried={carried} rows={rows} proved={} reasons={actual:?}",
                table["rowsProved"]
            );
        }
        let counts = &shown["counts"];
        let (query_objects, views, query_rows) = [
            (3, 0, 0),
            (12, 0, 0),
            (2, 2, 4),
            (2, 1, 2),
            (6, 0, 0),
            (0, 0, 0),
        ][i];
        let queries = shown["queries"].as_array();
        assert_eq!(queries.map_or(0, Vec::len), query_objects, "{name}");
        for query in queries
            .into_iter()
            .flatten()
            .filter(|q| q["state"] == "refused")
        {
            for reason in query["reasons"].as_array().unwrap() {
                let id = query["id"].as_str().unwrap_or("-");
                let code = reason["code"].as_str().unwrap();
                let cause = reason["cause"].as_str().unwrap();
                query_refusals.push(format!("{name} {id} {code} {cause}"));
            }
        }
        if query_objects > 0 {
            let skipped = [12, 12, 5, 13, 5][i];
            assert_eq!(
                counts["queryCounts"]["systemObjectsSkipped"], skipped,
                "{name}"
            );
        }
        let views_dir = out.join("Views");
        assert_eq!(views_dir.exists(), views > 0, "{name}");
        if views > 0 {
            assert_eq!(counts["queryCounts"]["offlineMatched"], views, "{name}");
            assert_eq!(counts["queryCounts"]["rowsProved"], query_rows, "{name}");
            assert!(views_dir.join("schema.sql").is_file(), "{name}");
        }
        if name == "synthetic4" {
            assert_eq!(
                shown["queries"][0]["orderBy"],
                json!([{"field": "Label", "descending": false, "exposed": true}])
            );
            assert_eq!(shown["queries"][0]["reasons"][0]["code"], "ACC0719");
        }
        assert_eq!(
            counts["files"].as_u64().unwrap(),
            3 + counts["carried"].as_u64().unwrap() * 2 + views * 2 + u64::from(views > 0)
        );
        assert_eq!(counts["files"], count_files(&out), "{name}");
        if name == "synthetic3" {
            let ddl = |path| fs::read_to_string(out.join(path)).unwrap();
            assert_eq!(ddl("Views/schema.sql"), "CREATE SCHEMA [rfm_query];\n");
            assert_eq!(
                ddl("Views/q0002.sql"),
                "CREATE VIEW [rfm_query].[say \"hi\"] AS\nSELECT s.[Name] AS [Name] FROM [dbo].[Order Details] AS s;\n"
            );
            assert_eq!(
                ddl("Check/q0002.sql"),
                concat!(
                    "CREATE VIEW [rfm_check].[q0002] AS\n",
                    "SELECT ROW_NUMBER() OVER (ORDER BY [h]) AS [n], [h]\n",
                    "FROM (\n    SELECT LOWER(CONVERT(char(64), HASHBYTES('SHA2_256',\n",
                    "        CONVERT(varbinary(max), 0x)\n",
                    "        + CASE WHEN [Name] IS NULL THEN 0x00 ELSE 0x02 + ",
                    "CONVERT(binary(8), CONVERT(bigint, DATALENGTH([Name]))) + CONVERT(varbinary(max), [Name]) END",
                    "), 2)) AS [h]\n    FROM [rfm_query].[say \"hi\"]\n) AS [x];\n",
                )
            );
            let build = ddl("database.sqlproj");
            let items = build
                .lines()
                .filter_map(|line| {
                    line.trim()
                        .strip_prefix("<Build Include=\"")?
                        .strip_suffix("\" />")
                })
                .collect::<Vec<_>>();
            assert_eq!(
                items,
                [
                    r"Check\schema.sql",
                    r"Views\schema.sql",
                    r"Tables\t0001.sql",
                    r"Tables\t0002.sql",
                    r"Views\q0001.sql",
                    r"Views\q0002.sql",
                    r"Check\t0001.sql",
                    r"Check\t0002.sql",
                    r"Check\q0001.sql",
                    r"Check\q0002.sql",
                ]
            );
        }
        for (total, key) in totals.iter_mut().zip([
            "carried",
            "refused",
            "rowsProved",
            "indexes",
            "relationshipIndexes",
            "textDisallowingEmpty",
            "validationRules",
            "relationships",
            "links",
        ]) {
            *total += counts[key].as_u64().unwrap();
        }
        assert_eq!(counts["defaults"], 0);
        assert!(counts["bytes"].as_u64().unwrap() > 0);
        println!("{name}: {counts}");
    }
    let codes = refusals.keys().map(String::as_str).collect::<Vec<_>>();
    assert_eq!(
        codes,
        ["ACC0701", "ACC0702", "ACC0703", "ACC0705", "ACC0706"]
    );
    for (code, reasons) in refusals {
        insta::assert_snapshot!(code, reasons.join("\n"));
    }
    insta::assert_snapshot!("query_refusals", query_refusals.join("\n"));
    assert_eq!(totals, [13, 4, 25, 8, 7, 16, 0, 9, 1]);
    println!(
        "carried, refused, rows proved, indexes, relationship indexes, text disallowing empty, validation rules, relationships, links: {totals:?}"
    );
}

#[test]
fn data_join_tree_carries_the_recorded_views_without_promoting_a_table_alias() {
    let source = bundle("query-join-tree");
    let workspace = Fixture::new("sentinel", b"");
    let out = workspace.dir().join("project");
    let shown = report(&data(source.dir(), &out, false));
    let queries = shown["queries"].as_array().unwrap();
    let carried: Vec<_> = queries.iter().filter(|q| q["live"] == "pending").collect();
    assert_eq!(carried.len(), 6);
    assert_eq!(
        carried
            .iter()
            .filter_map(|q| q["rows"].as_u64())
            .sum::<u64>(),
        57
    );
    assert_eq!(
        carried
            .iter()
            .filter(|q| q["state"] == "schemaOnly")
            .count(),
        1
    );
    assert_eq!(
        queries[7]["reasons"][0],
        json!({"code":"ACC0715","cause":"alias"})
    );
    let view = fs::read_to_string(out.join("Views/q0005.sql")).unwrap();
    assert!(view.contains("INNER JOIN [dbo].[Delta] AS u ON t.[ToD] = u.[DKey]"));
    assert!(view.contains("r.[Caption] AS [Card]"));
    assert!(out.join("Check/q0005.sql").is_file());
    assert!(!out.join("Views/q0008.sql").exists());
}

#[test]
fn data_query_star_writes_the_full_ordered_column_list() {
    let source = bundle("query-star");
    let workspace = Fixture::new("sentinel", b"");
    let out = workspace.dir().join("project");
    let shown = report(&data(source.dir(), &out, false));
    for (i, (name, projection, table, count, rows)) in [
        (
            "StarAll",
            "s.[Zulu] AS [Zulu], s.[Alpha] AS [Alpha], s.[StarNote] AS [StarNote]",
            "StarRows",
            3,
            3,
        ),
        (
            "StarQualified",
            "s.[PositionKey] AS [PositionKey], s.[Caption] AS [Caption]",
            "OrderedRows",
            2,
            2,
        ),
        (
            "StarZero",
            "s.[VacantText] AS [VacantText]",
            "VacantRows",
            1,
            0,
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let id = format!("q{:04}", i + 1);
        assert_eq!(
            fs::read_to_string(out.join("Views").join(format!("{id}.sql"))).unwrap(),
            format!(
                "CREATE VIEW [rfm_query].[{name}] AS\nSELECT {projection} FROM [dbo].[{table}] AS s;\n"
            )
        );
        assert!(
            fs::read_to_string(out.join("Check").join(format!("{id}.sql")))
                .unwrap()
                .contains(&format!("FROM [rfm_query].[{name}]"))
        );
        let q = &shown["queries"][i];
        assert_eq!(q["id"], id);
        assert_eq!(q["expandedColumns"], count);
        assert!(q.get("readsCalculatedField").is_none());
        assert_eq!(
            q["state"],
            if rows == 0 {
                "schemaOnly"
            } else {
                "offlineMatched"
            }
        );
        assert_eq!(q["live"], "pending");
        assert_eq!(q["rows"].as_u64().unwrap_or(0), rows);
        if i != 1 {
            assert_eq!(q["reasons"], json!([]), "{name}");
            assert!(q.get("orderBy").is_none(), "{name}");
            assert!(q.get("savedOrderBy").is_none(), "{name}");
        }
    }
    assert_eq!(
        fs::read_to_string(out.join("Check/q0002.sql")).unwrap(),
        "CREATE VIEW [rfm_check].[q0002] AS
SELECT ROW_NUMBER() OVER (ORDER BY [h]) AS [n], [h]
FROM (
    SELECT LOWER(CONVERT(char(64), HASHBYTES('SHA2_256',
        CONVERT(varbinary(max), 0x)
        + CASE WHEN [PositionKey] IS NULL THEN 0x00 ELSE 0x02 + CONVERT(binary(8), CONVERT(bigint, DATALENGTH(CONVERT(nvarchar(20), [PositionKey])))) + CONVERT(varbinary(max), CONVERT(nvarchar(20), [PositionKey])) END
        + CASE WHEN [Caption] IS NULL THEN 0x00 ELSE 0x02 + CONVERT(binary(8), CONVERT(bigint, DATALENGTH([Caption]))) + CONVERT(varbinary(max), [Caption]) END), 2)) AS [h]
    FROM [rfm_query].[StarQualified]
) AS [x];
"
    );
    let qualified = &shown["queries"][1];
    assert_eq!(
        qualified["reasons"],
        json!([{"code": "ACC0719", "cause": "orderBy"}])
    );
    assert_eq!(
        qualified["orderBy"],
        json!([{"field": "PositionKey", "descending": true, "exposed": true}])
    );
    assert_eq!(shown["counts"]["queryCounts"]["schemaOnly"], 1);
    assert_eq!(shown["counts"]["queryCounts"]["rowsProved"], 5);
    let build = fs::read_to_string(out.join("database.sqlproj")).unwrap();
    let items = build
        .lines()
        .filter_map(|line| {
            line.trim()
                .strip_prefix("<Build Include=\"")?
                .strip_suffix("\" />")
        })
        .collect::<Vec<_>>();
    assert_eq!(
        items,
        [
            r"Check\schema.sql",
            r"Views\schema.sql",
            r"Tables\t0001.sql",
            r"Tables\t0002.sql",
            r"Tables\t0003.sql",
            r"Views\q0001.sql",
            r"Views\q0002.sql",
            r"Views\q0003.sql",
            r"Check\t0001.sql",
            r"Check\t0002.sql",
            r"Check\t0003.sql",
            r"Check\q0001.sql",
            r"Check\q0002.sql",
            r"Check\q0003.sql",
        ]
    );
    assert_eq!(count_files(&out), 16);
    assert_eq!(shown["counts"]["files"], 16);
}

#[test]
fn data_query_star_withholds_all_views_for_an_equal_total_bag_mismatch() {
    let source = bundle("query-star");
    let root = source.dir();
    let mut oracle = rfm_access::bundle::open(root).unwrap().oracle;
    let result = oracle.queries[0].result.as_mut().unwrap();
    let path = root.join("oracle").join(&result.file);
    let rows = fs::read_to_string(&path).unwrap();
    let rows: Vec<_> = rows.split_inclusive('\n').collect();
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0], rows[1]);
    assert_ne!(rows[0], rows[2]);
    let wrong = [rows[0], rows[2], rows[2]].concat();
    result.sha256 = Sha256Digest::of(wrong.as_bytes());
    fs::write(&path, wrong).unwrap();
    save_access_oracle(root, &oracle);

    let workspace = Fixture::new("sentinel", b"");
    let out = workspace.dir().join("withheld");
    let output = data(root, &out, false);
    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    assert!(stderr(&output).contains("ACC0718:"));
    let shown: Value = serde_json::from_slice(&output.stdout).unwrap();
    let queries = shown["queries"].as_array().unwrap();
    assert_eq!(queries.len(), 3);
    for (q, cause) in queries.iter().zip([
        "queryProof",
        "withheldAfterQueryProof",
        "withheldAfterQueryProof",
    ]) {
        assert_eq!(q["reasons"], json!([{"code": "ACC0718", "cause": cause}]));
        assert!(q.get("expandedColumns").is_none());
    }
    let tabular = workspace.dir().join("tables-only");
    for q in &mut oracle.queries {
        q.result = None;
    }
    fs::remove_dir_all(root.join("oracle/queries")).unwrap();
    save_access_oracle(root, &oracle);
    let baseline = report(&data(root, &tabular, false));
    assert_eq!(shown["counts"]["files"], baseline["counts"]["files"]);
    assert!(!out.join("Views").exists());
    let files = |project: &Path| {
        ["Tables", "Check"]
            .into_iter()
            .flat_map(|dir| {
                fs::read_dir(project.join(dir)).unwrap().map(move |entry| {
                    let path = entry.unwrap().path();
                    (
                        path.strip_prefix(project).unwrap().to_owned(),
                        fs::read(path).unwrap(),
                    )
                })
            })
            .collect::<BTreeMap<_, _>>()
    };
    assert_eq!(files(&out), files(&tabular));
    for file in ["database.sqlproj", "Script.PostDeployment.sql"] {
        assert_eq!(
            fs::read(out.join(file)).unwrap(),
            fs::read(tabular.join(file)).unwrap()
        );
    }
}

#[test]
fn data_query_calculated_reads_the_computed_field_after_an_attachment() {
    let source = bundle("query-calculated");
    let workspace = Fixture::new("sentinel", b"");
    let out = workspace.dir().join("project");
    let shown = report(&data(source.dir(), &out, false));
    let q = &shown["queries"][0];
    assert_eq!(q["state"], "offlineMatched");
    assert_eq!(q["live"], "pending");
    assert_eq!(q["rows"], 6);
    assert_eq!(q["readsCalculatedField"], true);
    assert!(q.get("expandedColumns").is_none());
    assert_eq!(shown["counts"]["attachmentRowsProved"], 1);
    assert_eq!(
        fs::read_to_string(out.join("Views/q0001.sql")).unwrap(),
        "CREATE VIEW [rfm_query].[CalculatedRead] AS\nSELECT s.[CalcText] AS [CalcText] FROM [dbo].[CalculatedRows] AS s;\n"
    );
    let table = fs::read_to_string(out.join("Tables/t0001.sql")).unwrap();
    assert!(table.contains("[CalcText] AS (CONVERT(nvarchar(243),"));
    let hash_text = |text: &str| {
        let bytes = text
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>();
        let mut frame = vec![2];
        frame.extend_from_slice(&(bytes.len() as u64).to_be_bytes());
        frame.extend(bytes);
        Sha256Digest::of(&frame).to_string()
    };
    let expected = BTreeMap::from([
        (Sha256Digest::of(&[0]).to_string(), 4),
        (hash_text("文🧪tail  "), 1),
        (hash_text(&("a".repeat(121) + &"b".repeat(122))), 1),
    ]);
    let hashes = Command::new(env!("CARGO_BIN_EXE_rayfin-migrate"))
        .args(["access", "query-hashes"])
        .arg(source.dir())
        .arg("q0001")
        .output()
        .unwrap();
    assert!(hashes.status.success());
    let actual = serde_json::from_slice::<Vec<(String, String, u64)>>(&hashes.stdout).unwrap();
    assert_eq!(actual.len(), 3);
    assert_eq!(
        actual
            .into_iter()
            .map(|(id, hash, count)| {
                assert_eq!(id, "q0001");
                (hash, count)
            })
            .collect::<BTreeMap<_, _>>(),
        expected
    );
}

#[test]
fn data_summary_omits_paths_names_values_and_keys() {
    let source = bundle("synthetic2");
    let workspace = Fixture::new("sentinel", b"");
    let out = workspace.dir().join("PrivateProjectName");
    fs::create_dir(&out).unwrap();
    let full = data(source.dir(), &workspace.dir().join("full"), false);
    let full_text = String::from_utf8_lossy(&full.stdout);
    assert!(full.status.success());
    for sentinel in ["q0001", "AddColumn"] {
        assert!(full_text.contains(sentinel), "{sentinel}");
    }
    let output = data(source.dir(), &out, true);
    let counts = report(&output);
    assert_eq!(counts["published"], true);
    assert_eq!(counts["carried"], 3);
    assert_eq!(counts["byCode"]["ACC0702"], 3);
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        stderr(&output)
    );
    for secret in [
        "PrivateProjectName",
        "Item",
        "AddedExact",
        "Colours",
        "t0001",
        "q0001",
        "AddColumn",
        "SELECT",
        "ALTER TABLE",
        "package.accdt",
        "key",
    ] {
        assert!(!text.contains(secret), "summary exposed {secret}");
    }
    assert!(output.stderr.is_empty());
    assert!(out.join("database.sqlproj").is_file());

    let decimals = bundle("synthetic1");
    let out = workspace.dir().join("decimals");
    let output = data(decimals.dir(), &out, true);
    assert!(output.status.success(), "{}", stderr(&output));
    let decimal = "12.5000";
    assert!(
        fs::read_to_string(out.join("Script.PostDeployment.sql"))
            .unwrap()
            .contains(decimal)
    );
    assert!(
        !String::from_utf8_lossy(&output.stdout).contains(decimal)
            && !stderr(&output).contains(decimal),
        "summary exposed {decimal}"
    );
}

fn save_access_oracle(root: &Path, oracle: &Oracle) {
    fs::write(
        root.join("oracle/oracle.json"),
        serde_json::to_string_pretty(oracle).unwrap() + "\n",
    )
    .unwrap();
}

#[test]
fn data_query_summary_keeps_only_counts_for_named_refusal_loci() {
    let source = bundle("synthetic3");
    let root = source.dir();
    let mut oracle = rfm_access::bundle::open(root).unwrap().oracle;
    oracle.queries[0].sql = "SELECT [Order ID] FROM [AbsentSource]".into();
    oracle.queries[1].sql = "SELECT [AbsentColumn] FROM [Order Details]".into();
    save_access_oracle(root, &oracle);
    let workspace = Fixture::new("sentinel", b"");
    let full = data(root, &workspace.dir().join("full"), false);
    let summary = data(root, &workspace.dir().join("summary"), true);
    for locus in ["AbsentSource", "AbsentColumn"] {
        assert!(String::from_utf8_lossy(&full.stdout).contains(locus));
        assert!(!String::from_utf8_lossy(&summary.stdout).contains(locus));
        assert!(!stderr(&summary).contains(locus));
    }
    let counts = report(&summary);
    assert_eq!(counts["queryCounts"]["sourceAbsent"], 1);
    assert_eq!(counts["queryCounts"]["field"], 1);
}

#[test]
fn data_query_order_refusal_and_residue_have_separate_counts() {
    let source = bundle("synthetic3");
    let root = source.dir();
    let mut oracle = rfm_access::bundle::open(root).unwrap().oracle;
    oracle.queries[0].sql = "SELECT [Order ID], [Unit Price] FROM [Order Details] ORDER".into();
    oracle.queries[1].sql = "SELECT [Name] FROM [Order Details] ORDER BY [Order ID] DESC".into();
    save_access_oracle(root, &oracle);
    let workspace = Fixture::new("sentinel", b"");
    let out = workspace.dir().join("project");
    let shown = report(&data(root, &out, false));
    assert_eq!(
        shown["queries"][0]["reasons"],
        json!([{"code":"ACC0715","cause":"orderByUnsupported"}])
    );
    assert_eq!(
        shown["queries"][1]["reasons"],
        json!([{"code":"ACC0719","cause":"orderBy"}])
    );
    assert_eq!(
        shown["queries"][1]["orderBy"],
        json!([{"field":"Order ID","descending":true,"exposed":false}])
    );
    assert!(
        !fs::read_to_string(out.join("Views/q0002.sql"))
            .unwrap()
            .contains("ORDER BY")
    );
    let counts = &shown["counts"]["queryCounts"];
    assert_eq!(counts["orderByUnsupported"], 1);
    assert_eq!(counts["orderBy"], 1);
}

#[test]
fn data_query_external_not_run_has_separate_counts() {
    use rfm_access::bundle::{Finding, FindingDetail, QueryNotRunReason};

    let source = bundle("synthetic3");
    let root = source.dir();
    let mut oracle = rfm_access::bundle::open(root).unwrap().oracle;
    let missing = oracle.queries[0].result.take().unwrap();
    fs::remove_file(root.join("oracle").join(missing.file)).unwrap();
    let after = oracle
        .findings
        .iter()
        .position(|f| matches!(f.detail, FindingDetail::StartsWith { .. }))
        .unwrap();
    oracle.findings.insert(
        after,
        Finding {
            exporter: oracle.exporter.clone(),
            detail: FindingDetail::QueryNotRun {
                query: oracle.queries[0].id,
                reason: QueryNotRunReason::ExternalSource,
            },
        },
    );
    save_access_oracle(root, &oracle);
    let workspace = Fixture::new("sentinel", b"");
    let shown = report(&data(root, &workspace.dir().join("project"), false));
    assert_eq!(
        shown["queries"][0]["reasons"],
        json!([
            {"code":"ACC0712","cause":"externalSourceNotRun"},
            {"code":"ACC0714","cause":"externalSource"}
        ])
    );
    let counts = &shown["counts"]["queryCounts"];
    assert_eq!(counts["externalSourceNotRun"], 1);
    assert_eq!(counts["externalSource"], 1);
}

#[test]
fn data_query_missing_result_does_not_remove_its_package_part_or_carry_the_view() {
    let source = bundle("synthetic3");
    let root = source.dir();
    let mut oracle = rfm_access::bundle::open(root).unwrap().oracle;
    let result = oracle.queries[0].result.take().unwrap();
    fs::remove_file(root.join("oracle").join(result.file)).unwrap();
    save_access_oracle(root, &oracle);
    let workspace = Fixture::new("sentinel", b"");
    let out = workspace.dir().join("project");
    let shown = report(&data(root, &out, false));
    assert_eq!(
        shown["queries"][0]["reasons"],
        json!([{"code":"ACC0712","cause":"noResult"}])
    );
    assert!(!out.join("Views/q0001.sql").exists());
    assert!(out.join("Views/q0002.sql").is_file());
}

#[test]
fn query_hashes_requires_recorded_results_and_preserves_occurrences() {
    let source = bundle("synthetic3");
    let root = source.dir();
    let mut oracle = rfm_access::bundle::open(root).unwrap().oracle;
    let index = oracle.queries[0].result.as_mut().unwrap();
    let path = root.join("oracle").join(&index.file);
    let rows = b"2\t2.2500\n2\t2.2500\n";
    fs::write(&path, rows).unwrap();
    index.sha256 = Sha256Digest::of(rows);
    let missing = oracle.queries[1].result.take().unwrap();
    fs::remove_file(root.join("oracle").join(missing.file)).unwrap();
    save_access_oracle(root, &oracle);
    let hashes = |ids: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_rayfin-migrate"))
            .args(["access", "query-hashes"])
            .arg(root)
            .args(ids)
            .output()
            .unwrap()
    };
    for ids in [&["q9999"][..], &["q0002"], &["q0001", "q0002"]] {
        let output = hashes(ids);
        assert_eq!(
            output.status.code(),
            Some(1),
            "{ids:?}: {}",
            stderr(&output)
        );
        assert!(output.stdout.is_empty(), "{ids:?}");
    }
    let no_ids = hashes(&[]);
    assert_eq!(no_ids.status.code(), Some(2), "{}", stderr(&no_ids));
    assert!(no_ids.stdout.is_empty());
    let bags = report(&hashes(&["q0001"]));
    assert_eq!(bags.as_array().unwrap().len(), 1);
    assert_eq!(bags[0][0], "q0001");
    // SHA-256 of the framed UTF-16LE cells "2" and "2.2500".
    assert_eq!(
        bags[0][1],
        "0d1a95f3dd6bf75c3d7318c907e4a1c6a867afdbe50589a56268641be52d5907"
    );
    assert_eq!(bags[0][2], 2);

    let index = oracle.queries[0].result.as_mut().unwrap();
    fs::write(path, b"").unwrap();
    index.count = 0;
    index.sha256 = Sha256Digest::of(b"");
    save_access_oracle(root, &oracle);
    assert_eq!(report(&hashes(&["q0001"])), json!([]));
}

#[test]
fn data_query_proof_failure_keeps_attachment_hints_outside_summary() {
    use rfm_access::bundle::{Column, ValueType};

    let source = bundle("synthetic2");
    let root = source.dir();
    let mut oracle = rfm_access::bundle::open(root).unwrap().oracle;
    let query = oracle
        .queries
        .iter_mut()
        .find(|q| q.name == "ItemsPerShelf")
        .unwrap();
    query.sql = "SELECT [Label] FROM [Shelf]".into();
    let result = query.result.as_mut().unwrap();
    let rows = b"Invented mismatch\n";
    result.columns = vec![Column {
        name: "Label".into(),
        type_code: 10,
        value_type: ValueType::Text,
        scale: None,
    }];
    result.count = 1;
    result.sha256 = Sha256Digest::of(rows);
    fs::write(root.join("oracle").join(&result.file), rows).unwrap();
    save_access_oracle(root, &oracle);

    let workspace = Fixture::new("sentinel", b"");
    for (mode, summary) in [("full", false), ("summary", true)] {
        let output = data(root, &workspace.dir().join(mode), summary);
        let err = stderr(&output);
        assert_eq!(output.status.code(), Some(1), "{err}");
        assert!(
            err.contains("ACC0718:") && err.contains("(queryProof)"),
            "{err}"
        );
        assert_eq!(
            err.contains(
                "ACC0702: t0001 attachment field \"Files\" is count-only; re-export the bundle."
            ),
            !summary,
            "{err}"
        );
        if summary {
            assert!(!err.contains("ACC0702:"));
        }
    }
}

#[test]
fn data_query_proof_refuses_an_altered_row_and_keeps_table_files() {
    let source = bundle("synthetic3");
    let root = source.dir();
    let mut oracle = rfm_access::bundle::open(root).unwrap().oracle;
    let index = oracle.queries[0].result.as_mut().unwrap();
    let path = root.join("oracle").join(&index.file);
    let rows = fs::read_to_string(&path).unwrap();
    let (first, rest) = rows.split_once('\n').unwrap();
    let (id, price) = first.split_once('\t').unwrap();
    assert_ne!(price, "999.0000");
    let altered = format!("{id}\t999.0000\n{rest}");
    index.sha256 = Sha256Digest::of(altered.as_bytes());
    fs::write(path, altered).unwrap();
    save_access_oracle(root, &oracle);

    let workspace = Fixture::new("sentinel", b"");
    let out = workspace.dir().join("mismatch");
    let output = data(root, &out, false);
    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    assert!(stderr(&output).contains(
        "ACC0718: query views withheld; the table project staged for the table proof was published without re-proving it (queryProof)"
    ));
    let refused: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(refused["published"], true);
    assert_eq!(refused["counts"]["files"], count_files(&out));
    for (i, cause) in ["queryProof", "withheldAfterQueryProof"]
        .into_iter()
        .enumerate()
    {
        assert_eq!(refused["queries"][i]["state"], "refused");
        assert_eq!(
            refused["queries"][i]["reasons"],
            json!([{"code": "ACC0718", "cause": cause}])
        );
    }

    let summary = data(root, &workspace.dir().join("summary"), true);
    assert_eq!(summary.status.code(), Some(1));
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&summary.stdout),
        stderr(&summary)
    );
    for sentinel in ["q0001", "It's mine", "SELECT", "999.0000"] {
        assert!(!text.contains(sentinel), "summary exposed {sentinel}");
    }
    let summary: Value = serde_json::from_slice(&summary.stdout).unwrap();
    assert_eq!(summary["byCode"]["ACC0718"], 2);
    assert!(summary.get("queries").is_none());

    let tabular = workspace.dir().join("tables-only");
    for query in &mut oracle.queries {
        query.result = None;
    }
    fs::remove_dir_all(root.join("oracle/queries")).unwrap();
    save_access_oracle(root, &oracle);
    let output = data(root, &tabular, false);
    assert_eq!(report(&output)["published"], true);
    assert!(!out.join("Views").exists());
    for dir in ["Tables", "Check"] {
        let files = |project: &Path| {
            fs::read_dir(project.join(dir))
                .unwrap()
                .map(|entry| {
                    let entry = entry.unwrap();
                    (entry.file_name(), fs::read(entry.path()).unwrap())
                })
                .collect::<BTreeMap<_, _>>()
        };
        assert_eq!(files(&out), files(&tabular), "{dir}");
    }
    for file in ["database.sqlproj", "Script.PostDeployment.sql"] {
        assert_eq!(
            fs::read(out.join(file)).unwrap(),
            fs::read(tabular.join(file)).unwrap(),
            "{file}"
        );
    }
}

#[test]
fn data_query_saved_text_uses_its_switch_and_reports_sort_keys() {
    let workspace = Fixture::new("sentinel", b"");
    for (case, switch) in [("on", "-1"), ("off", "0"), ("omitted", "")] {
        let source = bundle("synthetic3");
        let root = source.dir();
        let mut oracle = rfm_access::bundle::open(root).unwrap().oracle;
        let property = |name| {
            if switch.is_empty() {
                String::new()
            } else {
                format!("dbBoolean \"{name}\" =\"{switch}\"\r\n")
            }
        };
        let package = fixture("synthetic3")
            .replace_file(
                "template/database/objects/queryIt0x27smine.txt",
                format!(
                    "dbMemo \"SQL\" =\"SELECT [Order ID], [Unit Price] FROM [Order Details];\"\r\n\
                     dbText \"Filter\" =\"[Order ID]>0\"\r\n{}",
                    property("FilterOnLoad")
                ),
            )
            .replace_file(
                "template/database/objects/querysay0x22hi0x22.txt",
                format!(
                    "dbMemo \"SQL\" =\"SELECT [Name] FROM [Order Details];\"\r\n\
                     dbText \"OrderBy\" =\"[Order Details].[Order ID] DESC, [Name], [SAY \\042HI\\042].[Name] DESC\"\r\n{}",
                    property("OrderByOn")
                ),
            )
            .build();
        oracle.package.bytes = package.len() as u64;
        oracle.package.sha256 = Sha256Digest::of(&package);
        fs::write(root.join("package.accdt"), package).unwrap();
        save_access_oracle(root, &oracle);

        let out = workspace.dir().join(case);
        let report = report(&data(root, &out, false));
        let filtered = &report["queries"][0];
        let sorted = &report["queries"][1];
        assert_eq!(sorted["state"], "offlineMatched", "{case}");
        if switch == "0" {
            assert_eq!(filtered["state"], "offlineMatched");
            assert_eq!(filtered["reasons"], json!([]));
            assert_eq!(sorted["reasons"], json!([]));
            assert!(sorted.get("savedOrderBy").is_none());
        } else {
            assert_eq!(filtered["state"], "refused", "{case}");
            assert_eq!(
                filtered["reasons"],
                json!([{"code": "ACC0715", "cause": "savedFilter"}])
            );
            assert_eq!(
                sorted["reasons"],
                json!([{"code": "ACC0719", "cause": "savedOrderBy"}])
            );
            assert_eq!(
                sorted["savedOrderBy"],
                json!([
                    {"field": "Order ID", "descending": true, "exposed": false},
                    {"field": "Name", "descending": false, "exposed": true},
                    {"field": "Name", "descending": true, "exposed": true}
                ])
            );
        }
    }
}

#[test]
fn data_query_unbindable_saved_keys_report_residue_without_fabricating_keys() {
    let workspace = Fixture::new("sentinel", b"");
    for (i, sort) in [
        r"[say \042hi\042].[Order ID] DESC",
        "[Other].[Name] DESC",
        "[Name] DESC [Order ID]",
    ]
    .iter()
    .enumerate()
    {
        let source = bundle("synthetic3");
        let root = source.dir();
        let mut oracle = rfm_access::bundle::open(root).unwrap().oracle;
        let package = fixture("synthetic3")
            .replace_file(
                "template/database/objects/querysay0x22hi0x22.txt",
                format!(
                    "dbMemo \"SQL\" =\"SELECT [Name] FROM [Order Details];\"\r\n\
                     dbText \"OrderBy\" =\"{sort}\"\r\n"
                ),
            )
            .build();
        oracle.package.bytes = package.len() as u64;
        oracle.package.sha256 = Sha256Digest::of(&package);
        fs::write(root.join("package.accdt"), package).unwrap();
        save_access_oracle(root, &oracle);
        let out = workspace.dir().join(i.to_string());
        let shown = report(&data(root, &out, false));
        let query = &shown["queries"][1];
        assert_eq!(query["state"], "offlineMatched");
        assert_eq!(
            query["reasons"],
            json!([{"code":"ACC0719","cause":"savedOrderByUnresolved"}])
        );
        assert!(query.get("savedOrderBy").is_none());
    }
}

#[test]
fn data_query_opaque_order_by_obeys_its_switch() {
    let workspace = Fixture::new("sentinel", b"");
    for (i, (sort, switch, unresolved)) in [
        (
            "OrderBy = Begin\r\nEnd\r\n",
            "dbBoolean \"OrderByOn\" =\"-1\"\r\n",
            true,
        ),
        ("OrderBy = Begin\r\nEnd\r\n", "", true),
        (
            "OrderBy = Begin\r\nEnd\r\n",
            "dbBoolean \"OrderByOn\" =\"0\"\r\n",
            false,
        ),
        ("dbText \"OrderBy\" =\"\"\r\n", "", false),
        ("orderBY = Begin\r\nEnd\r\n", "", true),
        (
            "OrderBy = Begin\r\nEnd\r\ndbText \"OrderBy\" =\"[Name] DESC\"\r\n",
            "",
            true,
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let source = bundle("synthetic3");
        let root = source.dir();
        let mut oracle = rfm_access::bundle::open(root).unwrap().oracle;
        let package = fixture("synthetic3")
            .replace_file(
                "template/database/objects/querysay0x22hi0x22.txt",
                format!(
                    "dbMemo \"SQL\" =\"SELECT [Name] FROM [Order Details];\"\r\n{sort}{switch}"
                ),
            )
            .build();
        oracle.package.bytes = package.len() as u64;
        oracle.package.sha256 = Sha256Digest::of(&package);
        fs::write(root.join("package.accdt"), package).unwrap();
        save_access_oracle(root, &oracle);
        let out = workspace.dir().join(i.to_string());
        let shown = report(&data(root, &out, false));
        let query = &shown["queries"][1];
        assert_eq!(query["state"], "offlineMatched", "{i}");
        let reasons = if unresolved {
            json!([{"code":"ACC0719","cause":"savedOrderByUnresolved"}])
        } else {
            json!([])
        };
        assert_eq!(query["reasons"], reasons, "{i}");
        assert!(query.get("savedOrderBy").is_none(), "{i}");
        assert!(
            !fs::read_to_string(out.join("Views/q0002.sql"))
                .unwrap()
                .contains("ORDER BY"),
            "{i}"
        );
    }
}

#[test]
fn data_query_opaque_filter_obeys_its_switch() {
    let workspace = Fixture::new("sentinel", b"");
    let block = "Filter = Begin\r\nEnd\r\n";
    for (i, (filter, switch, refused)) in [
        (block, "-1", true),
        (block, "", true),
        (block, "0", false),
        ("", "-1", false),
        ("dbText \"Filter\" =\"\"\r\n", "-1", false),
    ]
    .into_iter()
    .enumerate()
    {
        let source = bundle("synthetic3");
        let root = source.dir();
        let mut oracle = rfm_access::bundle::open(root).unwrap().oracle;
        let switch = if switch.is_empty() {
            String::new()
        } else {
            format!("dbBoolean \"FilterOnLoad\" =\"{switch}\"\r\n")
        };
        let package = fixture("synthetic3").replace_file(
            "template/database/objects/queryIt0x27smine.txt",
            format!("dbMemo \"SQL\" =\"SELECT [Order ID], [Unit Price] FROM [Order Details];\"\r\n{filter}{switch}"),
        ).build();
        oracle.package.bytes = package.len() as u64;
        oracle.package.sha256 = Sha256Digest::of(&package);
        fs::write(root.join("package.accdt"), package).unwrap();
        save_access_oracle(root, &oracle);
        let out = workspace.dir().join(i.to_string());
        let shown = report(&data(root, &out, false));
        let query = &shown["queries"][0];
        assert_eq!(out.join("Views/q0001.sql").exists(), !refused, "{i}");
        assert_eq!(
            query["reasons"],
            if refused {
                json!([{"code":"ACC0715","cause":"savedFilter"}])
            } else {
                json!([])
            },
            "{i}"
        );
    }
}

#[test]
fn data_query_empty_result_is_schema_only() {
    let source = bundle("synthetic3");
    let root = source.dir();
    let mut oracle = rfm_access::bundle::open(root).unwrap().oracle;
    let payload = root.join("oracle");
    let zero = Sha256Digest::of(b"");
    for query in &mut oracle.queries {
        let index = query.result.as_mut().unwrap();
        fs::write(payload.join(&index.file), b"").unwrap();
        index.count = 0;
        index.sha256 = zero;
    }
    save_access_oracle(root, &oracle);

    let workspace = Fixture::new("sentinel", b"");
    let mismatched = workspace.dir().join("nonempty-source");
    let failed = data(root, &mismatched, false);
    assert_eq!(failed.status.code(), Some(1), "{}", stderr(&failed));
    let failed: Value = serde_json::from_slice(&failed.stdout).unwrap();
    assert_eq!(failed["counts"]["byCode"]["ACC0718"], 2);
    assert!(
        failed["queries"]
            .as_array()
            .unwrap()
            .iter()
            .all(|q| q["reasons"][0]["cause"] == "queryProof")
    );
    assert!(!mismatched.join("Views").exists());

    let table = oracle.tables[0].rows.as_mut().unwrap();
    let path = payload.join(&table.file);
    fs::write(&path, b"").unwrap();
    fs::write(path.with_extension("hashes"), b"").unwrap();
    table.count = 0;
    table.sha256 = zero;
    table.hashes_sha256 = zero;
    save_access_oracle(root, &oracle);
    let out = workspace.dir().join("schema-only");
    let report = report(&data(root, &out, false));
    assert_eq!(report["counts"]["queryCounts"]["schemaOnly"], 2);
    assert_eq!(report["counts"]["queryCounts"]["rowsProved"], 0);
    assert!(
        report["counts"]["queryCounts"]
            .get("offlineMatched")
            .is_none()
    );
    for (i, query) in report["queries"].as_array().unwrap().iter().enumerate() {
        assert_eq!(query["state"], "schemaOnly");
        assert_eq!(query["live"], "pending");
        assert!(
            out.join("Views")
                .join(format!("q{:04}.sql", i + 1))
                .is_file()
        );
    }
}

#[test]
fn data_failures_do_not_publish_or_overwrite() {
    let source = bundle("synthetic1");
    let root = Fixture::new("sentinel", b"");
    let out = root.dir().join("project");
    fs::create_dir(&out).unwrap();
    let existing = out.join("keep.txt");
    fs::write(&existing, b"keep").unwrap();
    let refused = data(source.dir(), &out, false);
    assert_eq!(refused.status.code(), Some(1));
    assert_eq!(fs::read(&existing).unwrap(), b"keep");
    assert_eq!(fs::read_dir(&out).unwrap().count(), 1);
    fs::remove_dir_all(&out).unwrap();

    let oracle = rfm_access::bundle::open(source.dir()).unwrap().oracle;
    let last = oracle
        .queries
        .iter()
        .rev()
        .find_map(|q| q.result.as_ref())
        .unwrap();
    fs::write(source.dir().join("oracle").join(&last.file), b"corrupt\n").unwrap();
    let refused = data(source.dir(), &out, false);
    assert_eq!(refused.status.code(), Some(1));
    assert!(!out.exists());
    assert_eq!(fs::read_dir(root.dir()).unwrap().count(), 1);
}

#[test]
fn data_refuses_failed_proof_disagreement_and_no_carried_table() {
    use rfm_access::bundle::open;

    let workspace = Fixture::new("sentinel", b"");
    let out = workspace.dir().join("project");
    let check = |source: &Path, summary: bool| {
        let output = data(source, &out, summary);
        assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
        assert!(!out.exists());
        let contents: Vec<_> = fs::read_dir(workspace.dir())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(contents, ["sentinel"]);
        serde_json::from_slice::<Value>(&output.stdout)
            .unwrap_or_else(|error| panic!("{error}: {}", stderr(&output)))
    };
    let disagreement = bundle_with_inventory_disagreement();
    assert_eq!(check(disagreement.dir(), true)["byCode"]["ACC0806"], 1);

    let withheld = bundle("synthetic6");
    let mut oracle = open(withheld.dir()).unwrap().oracle;
    let index = oracle.tables[0].rows.take().unwrap();
    let rows = withheld.dir().join("oracle").join(index.file);
    fs::remove_file(rows.with_extension("hashes")).unwrap();
    fs::remove_file(&rows).unwrap();
    fs::remove_dir(rows.parent().unwrap()).unwrap();
    save_access_oracle(withheld.dir(), &oracle);
    let report = check(withheld.dir(), false);
    assert_eq!(report["published"], false);
    assert_eq!(report["counts"]["byCode"]["ACC0704"], 1);

    let proof = bundle_with_table_proof_difference();
    let report = check(proof.dir(), false);
    assert_eq!(report["published"], false);
    assert_eq!(report["counts"]["byCode"]["ACC0710"], 1);
    assert_eq!(report["differences"][0]["key"], json!(["1"]));
    assert_eq!(report["differences"][0]["changed"], 1);
    let summary = check(proof.dir(), true);
    assert_eq!(summary["published"], false);
    assert_eq!(summary["byCode"]["ACC0710"], 1);
    assert!(!summary.to_string().contains("\"1\""));
}

fn bundle_with_inventory_disagreement() -> Fixture {
    let source = bundle("synthetic1");
    let mut oracle = rfm_access::bundle::open(source.dir()).unwrap().oracle;
    oracle.tables[0]
        .fields
        .iter_mut()
        .find(|f| f.type_code == 10 && f.required)
        .unwrap()
        .required = false;
    save_access_oracle(source.dir(), &oracle);
    source
}

fn bundle_with_table_proof_difference() -> Fixture {
    let proof = bundle("synthetic1");
    let mut oracle = rfm_access::bundle::open(proof.dir()).unwrap().oracle;
    let index = oracle.tables[2].rows.as_mut().unwrap();
    let rows_path = proof.dir().join("oracle").join(&index.file);
    let hashes_path = rows_path.with_extension("hashes");
    // The bundle hashes the text `-0`, but reading it back as an `int` gives `0`.
    let rows = fs::read_to_string(&rows_path)
        .unwrap()
        .replace("1\tNorth\t10\tfirst", "1\tNorth\t-0\tfirst");
    let hashes = fs::read_to_string(&hashes_path).unwrap();
    let (_, second) = hashes.split_once('\n').unwrap();
    let hashes =
        format!("b1a9f20da75c754c74c2202e74ff17513badc2fe6c89f669e63237efa2ec39d5\n{second}");
    fs::write(rows_path, &rows).unwrap();
    fs::write(hashes_path, &hashes).unwrap();
    index.sha256 = Sha256Digest::of(rows.as_bytes());
    index.hashes_sha256 = Sha256Digest::of(hashes.as_bytes());
    save_access_oracle(proof.dir(), &oracle);
    proof
}

fn forms_record(package: &Path, metadata: &[u8]) -> Value {
    let mut record: Value = serde_json::from_slice(metadata).unwrap();
    record["version"] = json!(2);
    record["packageSha256"] = json!(Sha256Digest::of(&fs::read(package).unwrap()));
    record
}

fn bound_forms_record(package: &Path, metadata: &[u8]) -> Fixture {
    Fixture::new(
        "forms-sources.json",
        &serde_json::to_vec(&forms_record(package, metadata)).unwrap(),
    )
}

fn run_forms(package: &Path, record: &Path, host: &str) -> Output {
    Command::new(env!("CARGO_BIN_EXE_rayfin-migrate"))
        .args(["access", "forms"])
        .arg(package)
        .arg("--sources")
        .arg(record)
        .args(["--form", host])
        .output()
        .unwrap()
}

#[test]
fn forms_sources_v2_works_with_a_renamed_copy() {
    let original = fixture("synthetic7").write_temp("Original.accdt");
    let record = bound_forms_record(original.path(), FORMS_ENGINE);
    let copy = original.dir().join("MyApp.accdt");
    fs::copy(original.path(), &copy).unwrap();
    let input = report(&run_forms(&copy, record.path(), "F3"));
    assert_eq!(input["app"]["title"], "MyApp");
}

#[test]
fn forms_sources_v2_refuses_a_record_for_a_different_package() {
    const QUERY: &str = "template/database/objects/queryqLots.txt";
    const DESIGN: &str = include_str!(
        "../../testkit/fixtures/access/synthetic7/template/database/objects/queryqLots.txt"
    );
    let original = fixture("synthetic7").write_temp("MyApp.accdt");
    let changed = fixture("synthetic7")
        .replace_file(
            QUERY,
            DESIGN.replacen(
                "    Expression =\"Lots.Received\"",
                "    Alias =\"Received\"\n    Expression =\"Lots.StageID\"",
                1,
            ),
        )
        .write_temp("MyApp.accdt");
    let record = bound_forms_record(original.path(), FORMS_ENGINE);
    let mut updated = forms_record(changed.path(), FORMS_ENGINE);
    let field = &mut updated["entities"]["query:qLots"]["columns"][1];
    assert_eq!(field["name"], "Received");
    field["type"] = json!(4);
    field["size"] = json!(4);
    let updated = Fixture::new("forms-sources.json", &serde_json::to_vec(&updated).unwrap());
    for (package, record, kind) in [
        (&original, &record, "dateTime"),
        (&changed, &updated, "longInteger"),
    ] {
        let input = report(&run_forms(package.path(), record.path(), "F3"));
        let field = input["entities"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entity| entity["id"] == "query:qLots")
            .and_then(|entity| {
                entity["fields"]
                    .as_array()?
                    .iter()
                    .find(|field| field["name"] == "Received")
            })
            .unwrap();
        assert_eq!(field["accessType"]["kind"], kind);
    }
    let output = run_forms(changed.path(), record.path(), "F3");
    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    assert!(output.stdout.is_empty());
    assert_eq!(
        stderr(&output).trim(),
        "error: ACC0612: Forms source record \"forms-sources.json\" does not belong to package \
         \"MyApp.accdt\". Take package.accdt and forms-sources.json from the same export; \
         a renamed copy of package.accdt is fine."
    );
}

#[test]
fn forms_sources_v2_refuses_incomplete_records() {
    let package = fixture("synthetic7").write_temp("MyApp.accdt");
    let record = forms_record(package.path(), FORMS_ENGINE);
    let changed = |key: &str, value: Option<Value>| {
        let mut record = record.clone();
        if let Some(value) = value {
            record[key] = value;
        } else {
            record.as_object_mut().unwrap().remove(key).unwrap();
        }
        serde_json::to_vec(&record).unwrap()
    };
    let raw = serde_json::to_vec(&record).unwrap();
    let control = Fixture::new("forms-sources.json", &raw);
    assert_eq!(
        report(&run_forms(package.path(), control.path(), "F3"))["forms"][0]["source"],
        "form:F3"
    );
    let mut malformed = raw.clone();
    malformed[0] = b'!';
    let mut failures = Vec::new();
    for (case, raw) in [
        ("truncated", raw[..raw.len() - 1].to_vec()),
        ("malformed", malformed),
        ("unknown version", changed("version", Some(json!(99)))),
        ("v1 with digest", changed("version", Some(json!(1)))),
        ("old v1 record", FORMS_ENGINE.to_vec()),
        ("not complete", changed("complete", Some(json!(false)))),
        ("no regional settings", changed("regional", None)),
        ("missing digest", changed("packageSha256", None)),
        (
            "malformed digest",
            changed(
                "packageSha256",
                Some(json!("InventedSecretMustNotBePrinted")),
            ),
        ),
    ] {
        let record = Fixture::new("forms-sources.json", &raw);
        let output = run_forms(package.path(), record.path(), "F3");
        let error = stderr(&output);
        if output.status.code() != Some(1)
            || !output.stdout.is_empty()
            || error.trim()
                != "error: ACC0612: \"forms-sources.json\" is not a complete version 2 \
                forms source record for \"MyApp.accdt\". Re-export with -FormsSources, using the \
                export.ps1 that came with this version of the tool."
        {
            failures.push(format!(
                "{case}: status {:?}, stdout {} bytes, stderr {:?}",
                output.status.code(),
                output.stdout.len(),
                error.trim()
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn forms_prints_a_data_app_input_for_the_requested_hosts() {
    let package = fixture("synthetic7").write_temp("synthetic7.accdt");
    let engine = bound_forms_record(package.path(), FORMS_ENGINE);
    let output = Command::new(env!("CARGO_BIN_EXE_rayfin-migrate"))
        .args(["access", "forms"])
        .arg(package.path())
        .arg("--sources")
        .arg(engine.path())
        .args(["--form", "F4", "--form", "f5"])
        .output()
        .unwrap();
    let data = report(&output);
    assert_eq!(data["database"], "database:synthetic7");
    assert_eq!(data["forms"][0]["source"], "form:F4");
    assert_eq!(data["forms"][1]["source"], "form:F5");
    assert_eq!(data["forms"].as_array().unwrap().len(), 2);
}

#[test]
fn forms_match_unbound_access_recording() {
    let package = fixture("unbound-single").write_temp("unbound-single.accdt");
    let engine = bound_forms_record(
        package.path(),
        include_bytes!("../../testkit/fixtures/access/unbound-single/engine.json"),
    );
    let reference: Value = serde_json::from_slice(include_bytes!(
        "../../testkit/fixtures/access/unbound-single/reference.json"
    ))
    .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_rayfin-migrate"))
        .args(["access", "forms"])
        .arg(package.path())
        .arg("--sources")
        .arg(engine.path())
        .args(["--form", "UnboundWitness"])
        .output()
        .unwrap();
    let data = report(&output);
    let [form] = data["forms"].as_array().unwrap().as_slice() else {
        panic!("expected exactly one form");
    };
    assert_eq!(form["source"], "form:UnboundWitness");
    assert_eq!(form["view"]["kind"], "single");
    assert_eq!(
        form.get("recordSource").is_some(),
        reference["bound"].as_bool().unwrap()
    );

    let controls: BTreeMap<_, _> = form["controls"]
        .as_array()
        .unwrap()
        .iter()
        .map(|control| (control["name"].as_str().unwrap(), control))
        .collect();
    let recorded = reference["controls"].as_object().unwrap();
    assert_eq!(form["controls"].as_array().unwrap().len(), recorded.len());
    for (name, expected) in recorded {
        let control = controls[name.as_str()];
        assert_eq!(control["rect"], expected["rect"], "{name}: wrong rectangle");
        let kind = match expected["type"].as_u64().unwrap() {
            100 => "label",
            101 => "rectangle",
            103 => "image",
            104 => "commandButton",
            122 => "residue",
            other => panic!("unexpected Access control type {other}"),
        };
        assert_eq!(control["kind"]["kind"], kind, "{name}: wrong control kind");
        if let Some(caption) = expected.get("caption") {
            assert_eq!(
                &control["kind"]["caption"], caption,
                "{name}: wrong caption"
            );
        }
    }

    let asset = data["assets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|asset| asset["file"] == controls["Mark"]["kind"]["picture"])
        .unwrap();
    let mark = &recorded["Mark"];
    assert_eq!(mark["pictureType"], 2);
    assert!(
        asset["name"]
            .as_str()
            .unwrap()
            .eq_ignore_ascii_case(mark["picture"].as_str().unwrap()),
        "Mark: wrong shared picture name"
    );
    let picture = rfm_fabric::encoding::base64_decode(asset["base64"].as_str().unwrap()).unwrap();
    assert_eq!(
        Sha256Digest::of(&picture).to_string(),
        reference["pictureSha256"].as_str().unwrap()
    );
    let refused = &controls["Uncarried"]["kind"];
    assert_eq!(refused["accessKind"], "ToggleButton");
    let residue = data["residue"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["id"] == refused["item"])
        .unwrap();
    assert_eq!(residue["code"], "ACC0601");
    assert!(
        data["slots"]
            .as_array()
            .unwrap()
            .iter()
            .any(|slot| slot["id"] == residue["slot"])
    );
}

#[test]
fn forms_forwards_inventory_diagnostics_only_for_reached_objects() {
    fn picture_warning(form: &str) -> String {
        let changed = form.replacen(
            "Begin Form\n",
            "Begin Form\n    PictureType =2\n    Picture =\"(none)\"\n",
            1,
        );
        assert_ne!(changed, form);
        changed
    }
    let package = fixture("synthetic7")
        .replace_file(
            "template/database/objects/formF4.txt",
            picture_warning(include_str!(
                "../../testkit/fixtures/access/synthetic7/template/database/objects/formF4.txt"
            )),
        )
        .replace_file(
            "template/database/objects/formM0.txt",
            picture_warning(include_str!(
                "../../testkit/fixtures/access/synthetic7/template/database/objects/formM0.txt"
            )),
        )
        .write_temp("synthetic7.accdt");
    let full = report(&inventory(package.path(), false));
    let read = full["diagnostics"].as_array().unwrap();
    let picture = |document| {
        read.iter()
            .find(|diagnostic| {
                diagnostic["code"] == codes::SHARED_PICTURE.as_str()
                    && diagnostic["location"]["document"] == document
            })
            .unwrap()
    };
    let reached = picture("template/database/objects/formF4.txt");
    let unrelated = picture("template/database/objects/formM0.txt");
    let query = read
        .iter()
        .find(|diagnostic| {
            diagnostic["code"] == codes::QUERY_NEEDS_ENGINE.as_str()
                && diagnostic["node"] == "query:qLots"
        })
        .unwrap();
    let query_coverage = read
        .iter()
        .find(|diagnostic| {
            diagnostic["code"] == codes::UNHANDLED_TEXT.as_str()
                && diagnostic["location"]["document"] == "template/database/objects/queryqLots.txt"
        })
        .unwrap();
    let engine = bound_forms_record(package.path(), FORMS_ENGINE);
    let output = Command::new(env!("CARGO_BIN_EXE_rayfin-migrate"))
        .args(["access", "forms"])
        .arg(package.path())
        .arg("--sources")
        .arg(engine.path())
        .args(["--form", "F3"])
        .output()
        .unwrap();
    let form_input = report(&output);
    let diagnostics = form_input["diagnostics"].as_array().unwrap();
    assert!(
        diagnostics.contains(reached),
        "reached subform warning was lost"
    );
    assert!(
        diagnostics.contains(query),
        "reached query diagnostic was lost"
    );
    assert!(
        diagnostics.contains(query_coverage),
        "reached query's document warning was lost"
    );
    assert!(
        !diagnostics.contains(unrelated),
        "unreached form warning was forwarded"
    );
}

const MODULE_PART: &str = "template/database/objects/moduleHelpers.txt";

fn assert_module_notice_is_repeated(
    package: TwbxBuilder,
    document: &str,
    code: DiagnosticCode,
    severity: Severity,
) {
    let package = package.write_temp("synthetic7.accdt");
    let full = report(&inventory(package.path(), false));
    let notice = full["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .find(|diagnostic| {
            diagnostic["code"] == code.as_str() && diagnostic["location"]["document"] == document
        })
        .unwrap();
    assert_eq!(notice["severity"], json!(severity));
    assert_forms_repeat_notices(&package, &[notice], &[]);
    let message = notice["message"].as_str().unwrap();
    if code == codes::OBJECT_WITHOUT_PART {
        assert_eq!(
            message,
            "The navigation pane names this VBA module and the package holds no part for it. \
             The VBA module's function names were not read; calls to its functions may be admitted."
        );
    } else {
        assert!(message.contains("functions may be admitted"));
    }
}

fn assert_forms_repeat_notices(package: &Fixture, expected: &[&Value], excluded: &[&Value]) {
    let engine = bound_forms_record(package.path(), FORMS_ENGINE);
    for host in ["F4", "F5"] {
        let output = Command::new(env!("CARGO_BIN_EXE_rayfin-migrate"))
            .args(["access", "forms"])
            .arg(package.path())
            .arg("--sources")
            .arg(engine.path())
            .args(["--form", host])
            .output()
            .unwrap();
        let input = report(&output);
        let diagnostics = input["diagnostics"].as_array().unwrap();
        for notice in expected {
            assert_eq!(
                diagnostics.iter().filter(|d| *d == *notice).count(),
                1,
                "{host} must repeat the inventory's {} diagnostic exactly once",
                notice["code"],
            );
        }
        for notice in excluded {
            assert!(!diagnostics.contains(notice));
        }
    }
}

#[test]
fn forms_repeats_the_notice_for_an_oversized_module() {
    assert_module_notice_is_repeated(
        fixture("synthetic7").file(MODULE_PART, vec![b'A'; 32 * 1024 * 1024 + 1]),
        MODULE_PART,
        codes::PART_TOO_LARGE,
        Severity::Warning,
    );
}

#[test]
fn forms_repeats_the_notice_for_an_unreadable_module() {
    assert_module_notice_is_repeated(
        fixture("synthetic7").file(MODULE_PART, b"\xff\xfeA".to_vec()),
        MODULE_PART,
        codes::UNREADABLE_PART,
        Severity::Error,
    );
}

#[test]
fn forms_repeats_the_notice_for_a_module_without_matching_metadata() {
    assert_module_notice_is_repeated(
        fixture("synthetic7").file(MODULE_PART, "Function Example()\nEnd Function"),
        MODULE_PART,
        codes::OBJECT_METADATA,
        Severity::Warning,
    );
}

#[test]
fn forms_repeats_the_notice_for_a_module_named_without_a_part() {
    const PANE: &str = "template/database/navpane.xml";
    assert_module_notice_is_repeated(
        fixture("synthetic7").replace_file(
            PANE,
            "<root><dataroot><MSysNavPaneObjectIDs><Name>Helpers</Name><Type>32775</Type>\
             </MSysNavPaneObjectIDs></dataroot></root>",
        ),
        PANE,
        codes::OBJECT_WITHOUT_PART,
        Severity::Warning,
    );
}

#[test]
fn forms_repeats_the_notice_for_an_msys_module_without_part() {
    const PANE: &str = "template/database/navpane.xml";
    assert_module_notice_is_repeated(
        fixture("synthetic7").replace_file(
            PANE,
            "<root><dataroot><MSysNavPaneObjectIDs><Name>MSysHelper</Name><Type>32775</Type>\
             </MSysNavPaneObjectIDs></dataroot></root>",
        ),
        PANE,
        codes::OBJECT_WITHOUT_PART,
        Severity::Warning,
    );
}

#[test]
fn forms_repeats_only_the_notices_for_navigation_type_without_module_part() {
    let package = fixture("synthetic7")
        .file(MODULE_PART, "Option Compare Database")
        .file(
            "template/database/objects/properties/moduleHelpers_Metadata.xml",
            r#"<AccessObject xmlns="http://schemas.microsoft.com/office/access/2005/04/template/object-metadata">
              <Type>Module</Type><Name>Helpers</Name></AccessObject>"#,
        )
        .file(
            "template/database/objects/_rels/moduleHelpers.txt.rels",
            r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
              <Relationship Id="Meta" Type="http://schemas.microsoft.com/office/access/2005/04/template/object-metadata"
                Target="properties/moduleHelpers_Metadata.xml"/>
            </Relationships>"#,
        )
        .replace_file(
            "template/database/navpane.xml",
            "<root><dataroot>\
               <MSysNavPaneObjectIDs><Name>Ghost/Here</Name><Type>42</Type></MSysNavPaneObjectIDs>\
               <MSysNavPaneObjectIDs><Name>Ghost%Elsewhere</Name></MSysNavPaneObjectIDs>\
               <MSysNavPaneObjectIDs><Name>F4</Name><Type>42</Type></MSysNavPaneObjectIDs>\
               <MSysNavPaneObjectIDs><Name>Helpers</Name><Type>42</Type></MSysNavPaneObjectIDs>\
             </dataroot></root>",
        )
        .write_temp("synthetic7.accdt");
    let full = report(&inventory(package.path(), false));
    let find = |node| {
        full["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .find(|d| d["code"] == codes::UNKNOWN_OBJECT_TYPE.as_str() && d["node"] == node)
            .unwrap()
    };
    assert_forms_repeat_notices(
        &package,
        &[
            find("object:Ghost%2FHere"),
            find("object:Ghost%25Elsewhere"),
            find("object:F4"),
        ],
        &[find("object:Helpers")],
    );
}

#[test]
fn forms_repeats_the_notice_for_an_oversized_refused_navigation_pane() {
    const PANE: &str = "template/database/navpane.xml";
    assert_module_notice_is_repeated(
        fixture("synthetic7").replace_file(PANE, vec![b' '; 32 * 1024 * 1024 + 1]),
        PANE,
        codes::PART_TOO_LARGE,
        Severity::Warning,
    );
}

#[test]
fn forms_repeats_the_notice_for_an_overlong_name_refused_navigation_pane() {
    const PANE: &str = "template/database/navpane.xml";
    let tag = "N".repeat(1025);
    assert_module_notice_is_repeated(
        fixture("synthetic7")
            .replace_file(PANE, format!("<root><dataroot><{tag}/></dataroot></root>")),
        PANE,
        codes::NAME_TOO_LONG,
        Severity::Warning,
    );
}

#[test]
fn forms_repeats_the_notice_for_an_unreadable_refused_navigation_pane() {
    const PANE: &str = "template/database/navpane.xml";
    assert_module_notice_is_repeated(
        fixture("synthetic7").replace_file(PANE, "<root><dataroot>"),
        PANE,
        codes::UNREADABLE_PART,
        Severity::Error,
    );
}

#[test]
fn forms_repeats_the_notice_for_an_absent_navigation_pane() {
    const PANE: &str = "template/database/navpane.xml";
    assert_module_notice_is_repeated(
        fixture("synthetic7").remove_file(PANE),
        PANE,
        codes::NAVIGATION_PANE_MISSING,
        Severity::Warning,
    );
}

fn assert_unchecked_pane_notice_is_repeated(pane: &str) {
    const PANE: &str = "template/database/navpane.xml";
    assert_module_notice_is_repeated(
        fixture("synthetic7").replace_file(PANE, pane),
        PANE,
        DiagnosticCode::from_static("ACC0510"),
        Severity::Warning,
    );
}

#[test]
fn forms_repeats_unchecked_navigation_pane_shape_without_dataroot() {
    assert_unchecked_pane_notice_is_repeated("<root/>");
}

#[test]
fn forms_repeats_unchecked_navigation_pane_shape_with_wrapped_rows() {
    assert_unchecked_pane_notice_is_repeated(
        "<root><dataroot><Wrapper><MSysNavPaneObjectIDs/></Wrapper></dataroot></root>",
    );
}

#[test]
fn forms_repeats_the_notice_for_unlisted_pane_rows_after_the_part_cap() {
    const PANE: &str = "template/database/navpane.xml";
    let rows: String = (0..101)
        .map(|i| format!("<MSysNavPaneObjectIDs><Name>Module{i}</Name><Type>32775</Type></MSysNavPaneObjectIDs>"))
        .collect();
    let package = fixture("synthetic7")
        .replace_file(PANE, format!("<root><dataroot>{rows}</dataroot></root>"))
        .write_temp("synthetic7.accdt");
    let full = report(&inventory(package.path(), false));
    let notice = full["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .find(|diagnostic| {
            diagnostic["code"] == codes::NAVIGATION_PANE_UNCHECKED.as_str()
                && diagnostic["location"]["document"] == PANE
        })
        .unwrap();
    assert_eq!(notice["severity"], json!(Severity::Warning));
    assert_eq!(
        notice["message"],
        "1 pane row that may name a module without a part was not listed as an individual finding; \
         calls to those modules' functions may be admitted."
    );
    assert_forms_repeat_notices(&package, &[notice], &[]);
}

const OVERSIZE_NOTE: &str = "invented oversized JSON";

fn oversized_json(name: &str, value: &Value) -> Fixture {
    let mut bytes = serde_json::to_vec(value).unwrap();
    bytes.resize(8 * 1024 * 1024 + 1, b' ');
    Fixture::new(name, &bytes)
}

fn assert_oversize(output: &Output, kind: &str) {
    assert!(!output.status.success(), "{kind} exceeded its byte limit");
    assert!(output.stdout.is_empty());
    let error = stderr(output);
    assert!(
        error.contains(&format!("{kind} is larger than 8388608 bytes")),
        "{error}"
    );
    assert!(!error.contains(OVERSIZE_NOTE));
}

#[test]
fn refuses_oversize_engine_metadata() {
    let package = fixture("synthetic7").write_temp("synthetic7.accdt");
    let mut engine: Value = serde_json::from_slice(FORMS_ENGINE).unwrap();
    engine["testNote"] = json!(OVERSIZE_NOTE);
    let engine = oversized_json("engine.json", &engine);
    let output = Command::new(env!("CARGO_BIN_EXE_rayfin-migrate"))
        .args(["access", "forms"])
        .arg(package.path())
        .arg("--sources")
        .arg(engine.path())
        .args(["--form", "F4"])
        .output()
        .unwrap();
    assert_oversize(&output, "engine metadata");
}

#[test]
fn refuses_oversize_form_gate_input() {
    let input = oversized_json("input.json", &json!(OVERSIZE_NOTE));
    let reference = Fixture::new("reference.json", b"{}");
    let output = Command::new(env!("CARGO_BIN_EXE_rayfin-migrate"))
        .args(["access", "form-gates"])
        .arg(input.path())
        .arg("--reference")
        .arg(reference.path())
        .args(["--dist", "."])
        .output()
        .unwrap();
    assert_oversize(&output, "data app input");
}

#[test]
fn refuses_oversize_form_gate_reference() {
    let input = Fixture::new(
        "input.json",
        include_bytes!("../../access/tests/expected/forms_f1.json"),
    );
    let reference = oversized_json("reference.json", &json!(OVERSIZE_NOTE));
    let output = Command::new(env!("CARGO_BIN_EXE_rayfin-migrate"))
        .args(["access", "form-gates"])
        .arg(input.path())
        .arg("--reference")
        .arg(reference.path())
        .args(["--dist", "."])
        .output()
        .unwrap();
    assert_oversize(&output, "form reference");
}

#[test]
fn an_empty_reference_cannot_pass_the_form_gates() {
    let mut input: Value =
        serde_json::from_str(include_str!("../../access/tests/expected/forms_f1.json")).unwrap();
    input["forms"] = json!([]);
    let input = Fixture::new("input.json", &serde_json::to_vec(&input).unwrap());
    let reference = Fixture::new(
        "reference.json",
        br#"{"version":1,"source":"Example","capturedWith":"Example","pages":[],"complete":true}"#,
    );
    let output = Command::new(env!("CARGO_BIN_EXE_rayfin-migrate"))
        .args(["access", "form-gates"])
        .arg(input.path())
        .arg("--reference")
        .arg(reference.path())
        .args(["--dist", "."])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(stderr(&output).contains("G2 did not compare any form evidence"));
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    for gate in ["g2", "g4a", "g4b"] {
        assert_eq!(report[gate]["counts"]["pass"], 0);
        assert_eq!(report[gate]["counts"]["fail"], 0);
    }
}

fn inventory(path: &Path, summary: bool) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_rayfin-migrate"));
    command.args(["access", "inventory"]).arg(path);
    if summary {
        command.arg("--summary");
    }
    command.output().expect("cannot run rayfin-migrate")
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn report(output: &Output) -> Value {
    assert!(output.status.success(), "{}", stderr(output));
    assert!(output.stderr.is_empty(), "{}", stderr(output));
    assert!(output.stdout.ends_with(b"\n"));
    serde_json::from_slice(&output.stdout).expect("stdout must be JSON")
}

#[test]
fn inventory_long_help_explains_that_the_json_can_change() {
    let output = Command::new(env!("CARGO_BIN_EXE_rayfin-migrate"))
        .args(["access", "inventory", "--help"])
        .output()
        .expect("cannot run rayfin-migrate");
    assert!(output.status.success(), "{}", stderr(&output));
    let help = std::str::from_utf8(&output.stdout)
        .unwrap()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    assert!(help.contains(
        "The shape of this output is not yet a contract: it can change between merges while this source is in progress."
    ));
    assert!(help.contains("The complete output is as sensitive as the database."));
}

#[test]
fn inventory_prints_full_pretty_json_for_a_package() {
    let package = fixture("synthetic4").write_temp("synthetic4.accdt");
    let output = inventory(package.path(), false);
    let report = report(&output);
    assert!(report.get("counts").is_none());
    assert!(report.get("objects").is_none());
    insta::assert_snapshot!(
        "synthetic4_inventory",
        std::str::from_utf8(&output.stdout).unwrap()
    );
}

#[test]
fn summary_prints_the_exact_counts_and_codes_for_synthetic2() {
    let bytes = fixture("synthetic2").build();
    let sha256: String = Sha256::digest(&bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let package = Fixture::new("synthetic2.accdt", &bytes);
    let expected: Value = serde_json::from_str(SYNTHETIC_2).unwrap();
    let xml: Value = serde_json::from_str(include_str!(
        "../../access/tests/expected/coverage-xml-split.json"
    ))
    .unwrap();
    let mut text = expected["coverageTotals"]["text"].clone();
    text["unhandledBlocks"] = json!(14);
    text["properties"] = json!({
        "total": 250, "consumed": 219, "generic": 161, "ignored": 2, "unhandled": 29
    });
    let full = report(&inventory(package.path(), false));
    assert_eq!(full["inventory"]["counts"]["readsExternalSource"], 2);
    assert_eq!(full["inventory"]["counts"]["externalSourceUndecided"], 0);
    let gap_parts = full["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|item| item["code"] == codes::UNHANDLED_TEXT.as_str())
        .count();
    assert!(gap_parts > 0);
    assert_eq!(
        report(&inventory(package.path(), true)),
        json!({
            "sha256": sha256,
            "bytes": bytes.len(),
            "read": "inventory",
            "templateFormat": expected["templateFormat"].as_str().unwrap().parse::<u8>().unwrap(),
            "parts": {
                "total": expected["parts"]["total"],
                "byKind": expected["parts"]["byKind"],
                "unrecognised": 0
            },
            "counts": expected["inventory"]["counts"],
            "coverage": { "xml": xml["synthetic2"], "text": text },
            "diagnostics": {
                "total": 7 + gap_parts,
                "bySeverity": { "info": 1, "warning": 6 + gap_parts },
                "byCode": {
                    "ACC0104": gap_parts, "ACC0201": 3, "ACC0301": 1, "ACC0401": 1, "ACC0501": 1, "ACC0502": 1
                }
            }
        })
    );
}

fn add_form(builder: TwbxBuilder, part: &str, name: &str, source: &str) -> TwbxBuilder {
    const OBJECTS: &str = "template/database/objects";
    builder
        .file(format!("{OBJECTS}/form{part}.txt"), source)
        .file(
            format!("{OBJECTS}/_rels/form{part}.txt.rels"),
            format!(
                r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
                  <Relationship Id="Meta" Type="http://schemas.microsoft.com/office/access/2005/04/template/object-metadata"
                                Target="properties/form{part}_Metadata.xml"/>
                </Relationships>"#
            ),
        )
        .file(
            format!("{OBJECTS}/properties/form{part}_Metadata.xml"),
            format!(
                r#"<AccessObject xmlns="http://schemas.microsoft.com/office/access/2005/04/template/object-metadata">
                  <Type>Form</Type><Name>{name}</Name>
                </AccessObject>"#
            ),
        )
}

fn nav_forms(names: &[&str]) -> String {
    let rows: String = names
        .iter()
        .map(|name| {
            format!(
                "<MSysNavPaneObjectIDs><Name>{name}</Name><Type>32768</Type></MSysNavPaneObjectIDs>"
            )
        })
        .collect();
    format!("<root><dataroot>{rows}</dataroot></root>")
}

#[test]
fn refused_objects_keep_their_code_and_position_without_names_in_summary() {
    const BODY: &str = "ForensicUnreadableForm";
    const MISSING: &str = "ForensicMissingForm";
    const MACRO_OWNER: &str = "Shelf";
    let long_name = "OverLimitFormName".repeat(65);
    let template = || TwbxBuilder::new().file("template/template.xml", TEMPLATE_XML);
    let limited = format!(
        "<root>{}</root>",
        "<item xmlns:x='urn:synthetic'/>".repeat(65)
    );
    for (builder, list, code, name, forbidden) in [
        (
            add_form(template(), "Unparsed", BODY, "End\n"),
            "forms",
            "ACC0001",
            Some(BODY),
            BODY,
        ),
        (
            fixture("synthetic2").replace_file(
                "template/database/objects/dataMacros/datamacrosShelf.axl",
                limited,
            ),
            "dataMacros",
            "ACC0002",
            Some(MACRO_OWNER),
            MACRO_OWNER,
        ),
        (
            add_form(template(), "Excessive", &long_name, "Begin Form\nEnd\n"),
            "forms",
            "ACC0005",
            None,
            long_name.as_str(),
        ),
        (
            template().file("template/database/navpane.xml", nav_forms(&[MISSING])),
            "forms",
            "ACC0501",
            Some(MISSING),
            MISSING,
        ),
    ] {
        let package = builder.write_temp("refusals.accdt");
        let full = report(&inventory(package.path(), false));
        let mut entry = json!({"read": false, "refusedBy": code, "position": 0});
        if let Some(name) = name {
            entry["name"] = json!(name);
        }
        assert_eq!(full["inventory"][list], json!([entry]), "{code}");
        let counts = &full["inventory"]["counts"];
        assert_eq!(counts[list], 0, "{code}");
        assert_eq!(counts["notRead"][list], 1, "{code}");
        let summary = private_report(&package, true, &[forbidden]);
        assert_eq!(&summary["counts"], counts, "{code}");
        assert_eq!(summary["diagnostics"]["byCode"][code], 1, "{code}");
    }
}

#[test]
fn refused_and_missing_positions_share_one_kind_order() {
    const BODY: &str = "ForensicRefused";
    const MISSING_FIRST: &str = "ZMissingForm";
    const MISSING_SECOND: &str = "AMissingForm";
    let template = TwbxBuilder::new()
        .file("template/template.xml", TEMPLATE_XML)
        .file(
            "template/database/navpane.xml",
            nav_forms(&[MISSING_FIRST, BODY, MISSING_SECOND]),
        );
    let template = add_form(template, "Zulu", "AlphaRead", "Begin Form\nEnd\n");
    let template = add_form(template, "Alpha", BODY, "End\n");
    let template = add_form(template, "Middle", "ZuluRead", "Begin Form\nEnd\n");
    let package = template.write_temp("order.accdt");
    let full = report(&inventory(package.path(), false));
    let forms = full["inventory"]["forms"].as_array().unwrap();
    assert_eq!(forms.len(), 5);
    assert_eq!(forms[0]["name"], "AlphaRead");
    assert_eq!(forms[1]["name"], "ZuluRead");
    assert!(forms[..2].iter().all(|form| form.get("read").is_none()));
    assert_eq!(
        forms[2..],
        [
            json!({"read": false, "refusedBy": "ACC0001", "name": BODY, "position": 0}),
            json!({"read": false, "refusedBy": "ACC0501", "name": MISSING_FIRST, "position": 3}),
            json!({"read": false, "refusedBy": "ACC0501", "name": MISSING_SECOND, "position": 4}),
        ]
    );
    let summary = private_report(&package, true, &[BODY, MISSING_FIRST, MISSING_SECOND]);
    assert_eq!(summary["counts"]["forms"], 2);
    assert_eq!(summary["counts"]["notRead"], json!({"forms": 3}));
    assert_eq!(summary["diagnostics"]["byCode"]["ACC0501"], 2);
}

#[test]
fn summaries_do_not_print_file_or_object_names() {
    const FILE_NAME: &str = "planted-private-file-name.accdt";
    let words = summary_vocabulary();
    for (name, expected) in [
        (
            "synthetic1",
            include_str!("../../access/tests/expected/synthetic1.json"),
        ),
        ("synthetic2", SYNTHETIC_2),
        (
            "synthetic3",
            include_str!("../../access/tests/expected/synthetic3.json"),
        ),
        (
            "synthetic4",
            include_str!("../../access/tests/expected/synthetic4.json"),
        ),
    ] {
        let expected: Value = serde_json::from_str(expected).unwrap();
        let mut names = BTreeSet::from([FILE_NAME]);
        inventory_names(&expected["inventory"], &mut names);
        let package = fixture(name).write_temp(FILE_NAME);
        let summary = private_report(&package, true, &[FILE_NAME]);
        assert_no_inventory_names(&summary, &names, &words);
    }
}

#[test]
fn bundle_summary_keeps_only_counts_and_codes() {
    let fixture = bundle("synthetic5");
    let full = report(&inventory(fixture.dir(), false));
    let summary = report(&inventory(fixture.dir(), true));
    assert_eq!(full["oracle"]["tables"][0]["rows"], 28);
    assert!(full["oracle"]["findings"].is_array());
    assert!(summary.get("sha256").is_none());
    assert_eq!(
        summary["oracle"]["notExactInDouble"],
        json!({"currency": 2, "decimal": 1, "largeNumber": 2, "double": 0, "single": 0})
    );
    let mut names = BTreeSet::from(["package.accdt", "oracle.json"]);
    inventory_names(&full, &mut names);
    assert_no_inventory_names(&summary, &names, &summary_vocabulary());
}

#[test]
fn damaged_attachment_part_prints_inventory_json_and_fails() {
    let fixture = bundle("attachments");
    let part = fixture.dir().join("oracle/tables/t0001-a3.jsonl");
    let mut bytes = fs::read(&part).unwrap();
    bytes.push(b'\n');
    fs::write(part, bytes).unwrap();

    let output = inventory(fixture.dir(), true);
    let summary: Value = serde_json::from_slice(&output.stdout).expect("stdout must be JSON");
    assert_eq!(summary["diagnostics"]["byCode"]["ACC0817"], 1);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains("ACC0817: the bundle has missing or damaged attachment parts"),
        "{}",
        stderr(&output)
    );
}

#[test]
fn an_unexplained_bundle_difference_prints_counts_and_fails() {
    let fixture = bundle("synthetic1");
    let manifest = fixture.dir().join("oracle/oracle.json");
    let mut oracle: Oracle = serde_json::from_slice(&fs::read(&manifest).unwrap()).unwrap();
    let field = oracle
        .tables
        .iter_mut()
        .flat_map(|table| &mut table.fields)
        .find(|field| field.type_code == 12)
        .unwrap();
    field.size += 1;
    let name = field.name.clone();
    fs::write(
        manifest,
        serde_json::to_string_pretty(&oracle).unwrap() + "\n",
    )
    .unwrap();

    let output = inventory(fixture.dir(), true);
    assert_eq!(output.status.code(), Some(1));
    let errors = stderr(&output);
    assert!(errors.contains("ACC0806"));
    assert!(!errors.contains(&name));
    let summary: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(summary["diagnostics"]["byCode"]["ACC0806"], 1);
    let names = BTreeSet::from([name.as_str(), "package.accdt", "oracle.json"]);
    assert_no_inventory_names(&summary, &names, &summary_vocabulary());
}

fn inventory_names<'a>(value: &'a Value, names: &mut BTreeSet<&'a str>) {
    match value {
        Value::Array(values) => {
            for value in values {
                inventory_names(value, names);
            }
        }
        Value::Object(object) => {
            for (key, value) in object {
                if matches!(
                    key.as_str(),
                    "name"
                        | "column"
                        | "foreignColumn"
                        | "foreignName"
                        | "foreignTable"
                        | "table"
                        | "macro"
                ) && let Some(name) = value.as_str().filter(|name| !name.is_empty())
                {
                    names.insert(name);
                }
                inventory_names(value, names);
            }
        }
        _ => {}
    }
}

fn assert_no_inventory_names(value: &Value, names: &BTreeSet<&str>, words: &BTreeSet<String>) {
    const KEYS: &[&str] = &[
        "sha256",
        "bytes",
        "read",
        "templateFormat",
        "parts",
        "total",
        "byKind",
        "unrecognised",
        "counts",
        "tables",
        "tablesWithRows",
        "linkedTables",
        "dataMacros",
        "queries",
        "queriesSqlInPackage",
        "queriesSqlFromEngine",
        "forms",
        "reports",
        "macros",
        "modules",
        "relationships",
        "fields",
        "indexes",
        "rows",
        "controls",
        "eventHandlers",
        "embeddedMacros",
        "readsExternalSource",
        "externalSourceUndecided",
        "notRead",
        "coverage",
        "xml",
        "text",
        "elements",
        "attributes",
        "consumed",
        "generic",
        "ignored",
        "unhandled",
        "blocks",
        "anonymousBlocks",
        "binaryBlocks",
        "embeddedBlocks",
        "hexLines",
        "continuationLines",
        "codeLines",
        "unhandledBlocks",
        "properties",
        "diagnostics",
        "bySeverity",
        "byCode",
        "oracle",
        "notExactInDouble",
        "tableRows",
        "queriesWithResults",
        "queryRows",
        "findings",
        "currency",
        "decimal",
        "largeNumber",
        "double",
        "single",
    ];
    match value {
        Value::Object(object) => {
            for (key, value) in object {
                // Kind is the name of a synthetic table, but byKind is the tool's own key.
                assert!(!names.contains(key.as_str()), "summary key reveals {key}");
                assert!(
                    KEYS.contains(&key.as_str()) || words.contains(key),
                    "unknown summary key {key}"
                );
                assert_no_inventory_names(value, names, words);
            }
        }
        Value::Array(values) => {
            for value in values {
                assert_no_inventory_names(value, names, words);
            }
        }
        Value::String(text) => {
            assert!(
                !names.contains(text.as_str()),
                "summary value reveals {text}"
            );
            assert!(
                text == "inventory"
                    || words.contains(text)
                    || (text.len() == 64
                        && text
                            .bytes()
                            .all(|byte| { byte.is_ascii_digit() || matches!(byte, b'a'..=b'f') })),
                "summary contains a string outside its vocabulary"
            );
        }
        _ => {}
    }
}

fn summary_vocabulary() -> BTreeSet<String> {
    let kinds = [
        PartKind::Table,
        PartKind::TableRows,
        PartKind::LinkedTable,
        PartKind::DataMacro,
        PartKind::Query,
        PartKind::Form,
        PartKind::Report,
        PartKind::Macro,
        PartKind::Module,
        PartKind::ObjectProperties,
        PartKind::Relationships,
        PartKind::NavigationPane,
        PartKind::DatabaseProperties,
        PartKind::CodeReferences,
        PartKind::Template,
        PartKind::Resource,
        PartKind::Packaging,
        PartKind::Unrecognised,
    ];
    let severities = [Severity::Error, Severity::Warning, Severity::Info];
    let codes = [
        codes::UNREADABLE_PART,
        codes::PART_TOO_LARGE,
        codes::UNKNOWN_FORMAT,
        codes::DIAGNOSTIC_LIMIT,
        codes::NAME_TOO_LONG,
        codes::UNKNOWN_PART,
        codes::UNHANDLED_ELEMENT,
        codes::UNHANDLED_ATTRIBUTE,
        codes::UNHANDLED_TEXT,
        codes::NO_ACCESS_TYPE,
        codes::SUB_FIELD_DEPTH_LIMIT,
        codes::QUERY_CONNECTION,
        codes::QUERY_NEEDS_ENGINE,
        codes::RELATIONSHIP_NOT_ENFORCED,
        codes::RELATIONSHIP_INCOMPLETE,
        codes::OBJECT_WITHOUT_PART,
        codes::LINK_ONLY,
        codes::OBJECT_METADATA,
        codes::UNKNOWN_OBJECT_TYPE,
        codes::DUPLICATE_OBJECT,
        codes::CONNECTION_ADVISORY,
        codes::EXTERNAL_SOURCE_UNDECIDED,
        codes::HIDDEN_ENGINE_OBJECT,
        codes::ENGINE_FIELD_TYPE,
        codes::ENGINE_RELATIONSHIP_INDEX,
        codes::INVENTORY_DIFFERENCE,
        codes::NON_FINITE_VALUE,
        codes::FINER_THAN_MILLISECOND,
        codes::TABLE_ROWS_NOT_EXPORTED,
        codes::QUERY_NOT_RUN,
        codes::ENGINE_READ_FAILED,
        codes::OLDER_EXPORTER,
    ];
    kinds
        .into_iter()
        .map(|kind| serde_json::to_value(kind).unwrap())
        .chain(
            severities
                .into_iter()
                .map(|severity| serde_json::to_value(severity).unwrap()),
        )
        .map(|word| word.as_str().unwrap().to_owned())
        .chain(codes.into_iter().map(|code| code.to_string()))
        .collect()
}

#[test]
fn inventory_names_an_unrecognised_part_but_the_summary_only_counts_it() {
    const CANARY: &str = "widgetGauge";
    let name = format!("template/database/objects/{CANARY}.txt");
    let package = template_package()
        .file(name.as_str(), "x")
        .write_temp("synthetic.accdt");
    let full = report(&inventory(package.path(), false));
    let summary = private_report(&package, true, &[CANARY]);
    assert_eq!(full["parts"]["total"], 24);
    assert_eq!(full["parts"]["byKind"]["unrecognised"], 1);
    assert_eq!(full["parts"]["unrecognised"], json!([name]));
    assert_eq!(summary["parts"]["unrecognised"], 1);
    assert_eq!(summary["diagnostics"]["byCode"]["ACC0101"], 1);
}

#[test]
fn unhandled_text_labels_appear_only_in_full_coverage() {
    const KEYWORD: &str = "PlantedBlockKeyword";
    const PROPERTY: &str = "PlantedValueBlockName";
    let source = format!(
        "Operation =1\nBegin {KEYWORD}\n Extra =1\nEnd\n\
         dbMemo \"{PROPERTY}\" = Begin\n Extra =1\nEnd\n\
         Begin TextBox\n Extra =1\nEnd\n\
         dbMemo \"TextBox\" = Begin\n Extra =1\nEnd\n"
    );
    let package = fixture("synthetic2")
        .replace_file(QUERY_PART, source)
        .write_temp("synthetic.accdt");
    let full = report(&inventory(package.path(), false));
    let paths = full["coverage"]["text"]["unhandled"].as_array().unwrap();
    for label in [KEYWORD, "TextBox", "TextBox=", "PlantedValueBlockName="] {
        assert!(
            paths
                .iter()
                .any(|row| row["path"] == json!(["query", label]))
        );
    }
    let summary = private_report(&package, true, &[KEYWORD, PROPERTY]);
    assert!(summary["coverage"]["text"].get("unhandled").is_none());
}

#[test]
fn a_query_with_quoted_property_names_keeps_its_sql_without_leaking_names() {
    // These lines were measured in a synthetic Access query.
    let source = r#"dbMemo "SQL" ="SELECT ThingId, Label\015\012FROM Thing;\015\012"
dbMemo "Connect" =""
dbBoolean "ReturnsRecords" ="-1"
dbInteger "ODBCTimeout" ="60"
dbText "My Note" ="invented"
dbText "Note-2" ="invented"
dbText "Plain" ="invented"
dbText "Say \"it\" twice" ="invented"
dbText "a=b" ="invented"
dbText "café" ="invented"
dbText "Begin" ="invented"
dbText "trail " ="invented"
dbText "LLLLLLLLLLLLLLLLLLLLLLLLLLLLLLLLLLLLLLLLLLLLLLLLLLLLLLLLLLLLLLLL" ="invented"
dbText "back\\slash" ="invented"
dbText "semi;colon" ="invented"
Begin
End
"#;
    let package = fixture("synthetic2")
        .replace_file(QUERY_PART, source)
        .write_temp("synthetic.accdt");
    let full = report(&inventory(package.path(), false));
    let query = full["inventory"]["queries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|query| query["name"] == "Remote")
        .unwrap();
    assert_eq!(query["sql"], "SELECT ThingId, Label\r\nFROM Thing;\r\n");
    assert_eq!(query["sqlSource"], "package");

    let summary = private_report(
        &package,
        true,
        &[
            "SQL",
            "Connect",
            "ReturnsRecords",
            "ODBCTimeout",
            "My Note",
            "Note-2",
            "Plain",
            "Say \"it\" twice",
            "a=b",
            "café",
            "Begin",
            "trail ",
            &"L".repeat(64),
            r"back\slash",
            "semi;colon",
        ],
    );
    assert_eq!(summary["counts"]["queries"], 11);
    assert!(summary["diagnostics"]["byCode"].get("ACC0001").is_none());
}

#[test]
fn an_unclosed_quoted_property_name_reports_the_part_without_echoing_the_line() {
    const CANARY: &str = "PlantedUnclosedPropertyName";
    let package = fixture("synthetic2")
        .replace_file(QUERY_PART, format!("dbText \"{CANARY} =1\n"))
        .write_temp("synthetic.accdt");
    let full = private_report(&package, false, &[CANARY]);
    let remote = full["inventory"]["queries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|query| query["name"] == "Remote")
        .unwrap();
    assert_eq!(remote["read"], false);
    assert_eq!(remote["refusedBy"], "ACC0001");
    let summary = private_report(&package, true, &[CANARY]);
    assert_eq!(summary["diagnostics"]["byCode"]["ACC0001"], 1);
}

#[test]
fn invalid_template_format_text_is_absent_from_both_outputs() {
    const CANARY: &str = "Invented-format-canary; PWD=NOT-A-CREDENTIAL";
    let package = template_package()
        .replace_file(
            "template/template.xml",
            TEMPLATE_XML.replace(">2<", &format!(">{CANARY}<")),
        )
        .write_temp("synthetic.accdt");
    for summary in [false, true] {
        let result = private_report(
            &package,
            summary,
            &["Invented-format-canary", "NOT-A-CREDENTIAL"],
        );
        assert!(result.get("templateFormat").is_none());
        if summary {
            assert_eq!(
                result["diagnostics"]["byCode"][codes::UNKNOWN_FORMAT.as_str()],
                1
            );
        } else {
            assert!(
                result["diagnostics"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|diagnostic| { diagnostic["code"] == codes::UNKNOWN_FORMAT.as_str() })
            );
        }
    }
}

#[test]
fn inventory_prints_the_same_bytes_twice() {
    let package = fixture("synthetic4").write_temp("synthetic4.accdt");
    for summary in [false, true] {
        let first = inventory(package.path(), summary);
        let second = inventory(package.path(), summary);
        assert!(first.status.success() && second.status.success());
        assert_eq!(first.stdout, second.stdout);
    }
}

#[test]
fn summary_counts_findings_not_listed_individually() {
    let fields = r#"<xsd:element name="Field"/>"#.repeat(125);
    let schema = format!(
        r#"<xsd:schema xmlns:xsd="http://www.w3.org/2001/XMLSchema">
          <xsd:element name="Item"><xsd:complexType><xsd:sequence>{fields}</xsd:sequence>
          </xsd:complexType></xsd:element>
        </xsd:schema>"#,
    );
    let package = fixture("synthetic1")
        .replace_file("template/database/objects/tableItem.xsd", schema)
        .write_temp("synthetic.accdt");
    let full = report(&inventory(package.path(), false));
    let summary = report(&inventory(package.path(), true));
    let code = codes::NO_ACCESS_TYPE;
    let code = code.as_str();
    let listed = full["diagnostics"].as_array().unwrap();
    let for_code = listed.iter().filter(|item| item["code"] == code).count();
    let warnings = listed
        .iter()
        .filter(|item| item["severity"] == "warning")
        .count();
    assert_eq!(summary["diagnostics"]["byCode"][code], for_code + 24);
    assert_eq!(
        summary["diagnostics"]["bySeverity"]["warning"],
        warnings + 24
    );
    assert_eq!(summary["diagnostics"]["total"], listed.len() + 24);
    assert_eq!(full["diagnosticCounts"], summary["diagnostics"]);
}

#[test]
fn malformed_table_is_listed_even_after_the_non_error_diagnostic_cap() {
    const TABLE: &str = "template/database/objects/tableExample.xsd";
    let builder = (0..10_000).fold(
        TwbxBuilder::new().file("template/template.xml", TEMPLATE_XML),
        |builder, index| builder.file(format!("early/{index:05}.txt"), ""),
    );
    let package = builder
        .file(TABLE, "<planted-malformed-xml")
        .write_temp("synthetic.accdt");
    let full = report(&inventory(package.path(), false));
    let listed = full["diagnostics"].as_array().unwrap();
    assert_eq!(listed.len(), 10_002);
    assert_eq!(
        listed
            .iter()
            .filter(|item| item["code"] == codes::UNKNOWN_PART.as_str())
            .count(),
        10_000
    );
    let error = listed
        .iter()
        .find(|item| item["severity"] == "error")
        .unwrap();
    assert_eq!(error["code"], codes::UNREADABLE_PART.as_str());
    assert_eq!(error["location"]["document"], TABLE);
    let summary = private_report(&package, true, &[TABLE, "planted-malformed-xml"]);
    assert_eq!(full["diagnosticCounts"], summary["diagnostics"]);
    assert_eq!(summary["diagnostics"]["byCode"]["ACC0001"], 1);
    assert_eq!(summary["diagnostics"]["byCode"]["ACC0509"], 1);
    assert_eq!(summary["diagnostics"]["bySeverity"]["error"], 1);
}

#[test]
fn capped_sub_fields_do_not_print_source_on_stderr() {
    let open = r#"<xsd:element name="Nested" od:jetType="complex"><xsd:complexType><xsd:sequence>"#;
    let close = "</xsd:sequence></xsd:complexType></xsd:element>";
    let source = format!(
        r#"<!-- planted schema text -->
        <xsd:schema xmlns:xsd="http://www.w3.org/2001/XMLSchema"
                    xmlns:od="urn:schemas-microsoft-com:officedata">
          <xsd:element name="Item"><xsd:complexType><xsd:sequence>{}{}
          </xsd:sequence></xsd:complexType></xsd:element>
        </xsd:schema>"#,
        open.repeat(4),
        close.repeat(4),
    );
    let package = fixture("synthetic1")
        .replace_file("template/database/objects/tableItem.xsd", source)
        .write_temp("synthetic.accdt");
    let summary = private_report(&package, true, &["planted schema text"]);
    assert_eq!(summary["diagnostics"]["byCode"]["ACC0202"], 1);
}

#[test]
fn long_unicode_names_and_truncated_parts_do_not_print_source_on_stderr() {
    let wide = "字".repeat(1_025);
    let source = format!(
        r#"<!-- planted xml source -->
        <Template xmlns="http://schemas.microsoft.com/office/access/2005/04/template/start" {wide}="1">
          <TemplateFormat>2</TemplateFormat>
        </Template>"#,
    );
    let package = TwbxBuilder::new()
        .file("template/template.xml", source)
        .file(
            "template/database/databaseProperties.xml",
            b"<Application>planted truncated source\xc3".to_vec(),
        )
        .write_temp("synthetic.accdt");
    for summary in [false, true] {
        let output = private_report(
            &package,
            summary,
            &["planted xml source", "planted truncated source", &wide],
        );
        if summary {
            assert_eq!(output["diagnostics"]["byCode"]["ACC0005"], 1);
            assert_eq!(output["diagnostics"]["byCode"]["ACC0001"], 1);
        }
    }
}

fn private_report(package: &Fixture, summary: bool, forbidden: &[&str]) -> Value {
    let output = inventory(package.path(), summary);
    for &secret in forbidden {
        let escaped = serde_json::to_string(secret).unwrap();
        let escaped = escaped.trim_matches('"');
        for stream in [&output.stdout, &output.stderr] {
            let text = std::str::from_utf8(stream).unwrap();
            assert!(!text.contains(secret) && !text.contains(escaped));
        }
    }
    report(&output)
}

#[test]
fn original_secrets_are_absent_from_both_outputs_and_stderr() {
    let package = fixture("synthetic2").write_temp("synthetic2.accdt");
    for summary in [false, true] {
        let _ = private_report(
            &package,
            summary,
            &["NoSuchSource", "linked.accdb", r"C:\synthetic"],
        );
    }
}

#[test]
fn retained_connections_are_private_and_advisories_do_not_change_values() {
    const CANARY: &str = "INVENTED-MISSING-SOURCE-73";
    const QUERY: &str = "template/database/objects/queryParcelsPerCrate.txt";
    const FORM: &str = "template/database/objects/formCrateCard.txt";
    const SCHEMA: &str = "template/database/objects/tableCrate.xsd";
    let value = format!(
        r#"FROM [ODBC;DSN={CANARY}].Remote; FROM Remote IN '{CANARY}.accdb' [Text;DATABASE={CANARY}]; FROM Remote IN "{CANARY}.accdb" 'Excel 12.0;DATABASE={CANARY}'; Pwd = {CANARY}; UID = {CANARY}; PASSWORD = {CANARY}; user id = {CANARY}"#,
    );
    let access_text = value.replace('"', "\\\"");
    let xml_text = value.replace('"', "&quot;");
    let schema = format!(
        r#"<xsd:schema xmlns:xsd="http://www.w3.org/2001/XMLSchema" xmlns:od="urn:schemas-microsoft-com:officedata">
          <xsd:element name="Crate"><xsd:annotation><xsd:appinfo>
            <od:tableProperty name="PlantedPropertyName" value="{xml_text}"/>
          </xsd:appinfo></xsd:annotation></xsd:element>
        </xsd:schema>"#,
    );
    let form = format!(
        "Begin Form\n RecordSource =\"{access_text}\"\n Begin\n  Begin Section\n   Name =\"Detail\"\n   Begin\n    Begin ComboBox\n     Name =\"Picker\"\n     RowSource =\"{access_text}\"\n    End\n   End\n  End\n End\nEnd\n",
    );
    let package = fixture("synthetic4")
        .replace_file(
            QUERY,
            format!("dbMemo \"SQL\" =\"SELECT * {access_text}\"\n"),
        )
        .replace_file(FORM, form)
        .replace_file(SCHEMA, schema)
        .write_temp("synthetic.accdt");
    let output = inventory(package.path(), false);
    assert!(!stderr(&output).contains(CANARY));
    let full = report(&output);
    let summary = private_report(&package, true, &[CANARY, "PlantedPropertyName"]);
    let query = full["inventory"]["queries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|q| q["name"] == "ParcelsPerCrate")
        .unwrap();
    let form = full["inventory"]["forms"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["name"] == "CrateCard")
        .unwrap();
    let table = full["inventory"]["tables"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "Crate")
        .unwrap();
    for object in [query, form] {
        assert_eq!(object["externalSource"], "external");
    }
    assert_eq!(summary["counts"]["readsExternalSource"], 2);
    assert!(table.get("externalSource").is_none());
    assert_eq!(query["sql"], format!("SELECT * {value}"));
    assert_eq!(form["recordSource"], value);
    assert_eq!(form["controls"][0]["rowSource"], value);
    assert_eq!(
        table["properties"],
        json!([{"name": "PlantedPropertyName", "text": value}])
    );
    let code = codes::CONNECTION_ADVISORY;
    let code = code.as_str();
    assert_eq!(summary["diagnostics"]["byCode"][code], 4);
    let diagnostics = full["diagnostics"].as_array().unwrap();
    for finding in diagnostics {
        let message = finding["message"].as_str().unwrap();
        assert!(!message.contains(CANARY) && !message.contains("PlantedPropertyName"));
    }
    for label in ["SQL", "record source", "row source", "property 1"] {
        assert_eq!(
            diagnostics
                .iter()
                .filter(|d| d["code"] == code
                    && d["message"]
                        == format!("This value may hold a connection or a credential ({label})."))
                .count(),
            1
        );
    }
}

#[test]
fn planted_secrets_are_absent_even_when_the_query_cannot_be_read() {
    let query = concat!(
        "dbMemo \"SQL\" =\"SELECT 1 AS One\"\n",
        "dbMemo \"Connect\" =\"ODBC;DSN=Planted;UID=someone;PWD=PLANTED-SECRET-1\"\n",
        "Begin\nEnd\n",
    );
    let link = r"\\host\share\PLANTED-SECRET-2.accdb";
    let good = connection_package(query, link).write_temp("synthetic2.accdt");
    let bad = connection_package(&format!("{query}End\n"), link).write_temp("synthetic2.accdt");
    let full = private_report(&good, false, &["PLANTED-SECRET"]);
    let query = full["inventory"]["queries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|query| query["name"] == "Remote")
        .unwrap();
    assert_eq!(query["hasConnectionString"], true);
    assert_eq!(full["inventory"]["linkedTables"][0]["hasDataSource"], true);
    let _ = private_report(&good, true, &["PLANTED-SECRET"]);
    let bad_full = private_report(&bad, false, &["PLANTED-SECRET"]);
    assert!(
        bad_full["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == "ACC0001")
    );
    let bad_summary = private_report(&bad, true, &["PLANTED-SECRET"]);
    assert_eq!(bad_summary["diagnostics"]["byCode"]["ACC0001"], 1);
    assert_eq!(bad_summary["counts"]["readsExternalSource"], 1);
    assert_eq!(bad_summary["counts"]["externalSourceUndecided"], 0);
}

#[test]
fn a_database_file_fails_with_what_to_do_and_no_json() {
    let mut bytes = b"\x00\x01\x00\x00Standard ACE DB\x00".to_vec();
    bytes.resize(4096, 0);
    let fixture = Fixture::new("orders.accdb", &bytes);
    let output = inventory(fixture.path(), false);
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    let message = stderr(&output);
    assert!(message.starts_with("error: "), "{message}");
    assert!(message.contains("is an Access database"), "{message}");
    assert!(message.contains("save it as a template"), "{message}");
}

#[test]
fn a_packaged_workbook_fails_as_no_template() {
    let fixture = TwbxBuilder::minimal().write_temp("book.twbx");
    let output = inventory(fixture.path(), false);
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    assert!(
        stderr(&output).contains("not an Access template package"),
        "{}",
        stderr(&output)
    );
}

#[test]
fn an_unsafe_entry_name_does_not_appear_on_stderr() {
    for (name, marker) in [
        ("../planted-entry-name.txt", "planted-entry-name"),
        ("objects/PLANTED-ENTRY:private.xml", "PLANTED-ENTRY"),
    ] {
        let fixture = template_package()
            .file(name, "x")
            .write_temp("synthetic.accdt");
        for summary in [false, true] {
            let output = inventory(fixture.path(), summary);
            assert_eq!(output.status.code(), Some(1));
            assert!(output.stdout.is_empty());
            let message = stderr(&output);
            assert!(message.contains("unsafe entry name"));
            assert!(!message.contains(marker));
        }
    }
}

#[test]
fn a_missing_argument_is_a_usage_error() {
    let output = Command::new(env!("CARGO_BIN_EXE_rayfin-migrate"))
        .args(["access", "inventory"])
        .output()
        .expect("cannot run rayfin-migrate");
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
}
