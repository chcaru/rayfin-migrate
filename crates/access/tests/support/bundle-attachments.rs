use base64::{Engine as _, engine::general_purpose::STANDARD};

use super::super::{attachment, data, rows::hash_row, v1};
use super::{
    Cell, Error, Fixture, HASHES, ORACLE, Oracle, ROWS, Sha256Digest, Value, access, fs, json,
};

const PART: &str = "oracle/tables/t0001-a3.jsonl";
const OTHER: &str = "oracle/tables/t0001-a4.jsonl";

fn text(value: &Value) -> Cell {
    value
        .as_str()
        .map_or(Cell::Null, |s| Cell::Text(s.encode_utf16().collect()))
}

pub(super) fn refresh_hashes(parent: &mut Value) {
    let key = parent["key"]
        .as_array()
        .unwrap()
        .iter()
        .map(text)
        .collect::<Vec<_>>();
    for (i, file) in parent["files"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .enumerate()
    {
        let payload = STANDARD.decode(file["bytes"].as_str().unwrap()).unwrap();
        let mut row = key.clone();
        row.push(text(&json!((i + 1).to_string())));
        row.extend(
            ["name", "type", "flags", "timestamp", "url"]
                .iter()
                .map(|name| text(&file[*name])),
        );
        file["byteLength"] = json!(payload.len());
        file["sha256"] = json!(Sha256Digest::of(&payload));
        row.push(Cell::Binary(payload));
        file["rowSha256"] = json!(hash_row(&row));
    }
}

fn edit_part(fixture: &Fixture, mut edit: impl FnMut(&mut Value)) -> String {
    let original = fs::read_to_string(fixture.dir().join(PART)).unwrap();
    original
        .lines()
        .map(|line| {
            let mut parent: Value = serde_json::from_str(line).unwrap();
            edit(&mut parent);
            format!("{parent}\n")
        })
        .collect()
}

fn set_part(fixture: &Fixture, content: &str, digest: bool) {
    let mut oracle: Oracle =
        serde_json::from_slice(&fs::read(fixture.dir().join(ORACLE)).unwrap()).unwrap();
    if digest {
        oracle.tables[0].fields[2]
            .complex
            .as_mut()
            .unwrap()
            .attachment
            .as_mut()
            .unwrap()
            .sha256 = Sha256Digest::of(content.as_bytes());
    }
    super::write_oracle(fixture.dir(), &oracle);
    fs::write(fixture.dir().join(PART), content).unwrap();
}

fn refuse(fixture: &Fixture, case: &str) {
    let reason = refused_reason(fixture, case);
    assert_eq!(
        reason["attachmentRefusal"]["kind"],
        if case == "key" {
            "converter"
        } else {
            "damagedPart"
        },
        "{case}"
    );
    if case == "key" {
        assert_eq!(reason["attachmentRefusal"]["cause"], "unlinkedParent");
    }
}

fn refused_reason(fixture: &Fixture, case: &str) -> Value {
    let output = Fixture::new("sentinel", b"");
    let project = output.dir().join("not-published");
    let report = data::write_project(fixture.dir(), &project).unwrap();
    assert!(
        !report.published && !project.exists(),
        "{case}: must not publish the parent or any child"
    );
    let report = serde_json::to_value(report).unwrap();
    let reasons = report["tables"][0]["reasons"].as_array().unwrap();
    assert_eq!(reasons.len(), 1, "{case}");
    assert_eq!(reasons[0]["code"], "ACC0702", "{case}");
    assert_eq!(
        reasons[0]["field"],
        if case == "shared table bytes" {
            "Other"
        } else {
            "Files"
        },
        "{case}"
    );
    reasons[0].clone()
}

#[test]
fn attachment_malformed_flags_and_timestamps_fail_the_literal_round_trip() {
    for (field, invalid) in [
        ("flags", "not-an-integer"),
        ("timestamp", "2001-02-31T04:05:06.000"),
    ] {
        let fixture = access::bundle("attachments");
        let part = edit_part(&fixture, |row| {
            if row["key"] == json!(["1", "left"]) {
                row["files"][0][field] = json!(invalid);
                refresh_hashes(row);
            }
        });
        set_part(&fixture, &part, true);
        assert_eq!(
            refused_reason(&fixture, field)["attachmentRefusal"],
            json!({
                "kind": "converter", "cause": "invalidLiteral"
            })
        );
    }
}

#[test]
fn attachment_byte_change_length_and_missing_sha_refuse_by_field() {
    for case in [
        "bytes",
        "byteLength",
        "sha256",
        "rowSha256",
        "unknownMember",
    ] {
        let fixture = access::bundle("attachments");
        let part = edit_part(&fixture, |row| {
            if row["key"] != json!(["1", "left"]) {
                return;
            }
            let file = &mut row["files"][0];
            match case {
                "bytes" => {
                    let mut bytes = STANDARD.decode(file["bytes"].as_str().unwrap()).unwrap();
                    bytes[0] ^= 1;
                    file["bytes"] = json!(STANDARD.encode(bytes));
                }
                "byteLength" => file["byteLength"] = json!(1),
                "unknownMember" => file["unknownMember"] = json!(1),
                _ => {
                    file.as_object_mut().unwrap().remove(case);
                }
            }
        });
        set_part(&fixture, &part, true);
        refuse(&fixture, case);
    }
}

#[test]
fn attachment_part_bad_json_digest_and_unlinked_key_refuse_by_field() {
    for case in ["json", "digest", "key"] {
        let fixture = access::bundle("attachments");
        let mut part = edit_part(&fixture, |row| {
            if case == "key" && row["key"] == json!(["1", "left"]) {
                row["key"] = json!(["1", "bogus"]);
                refresh_hashes(row);
            }
        });
        if case == "json" {
            part.replace_range(0..1, "!");
        }
        if case == "digest" {
            part = part.replacen('{', " {", 1);
        }
        set_part(&fixture, &part, case != "digest");
        refuse(&fixture, case);
    }
}

#[test]
fn attachment_damaged_or_missing_part_is_diagnosed() {
    for missing in [false, true] {
        let fixture = access::bundle("attachments");
        let detail = if missing {
            fs::remove_file(fixture.dir().join(PART)).unwrap();
            "missing"
        } else {
            let part = edit_part(&fixture, |_| {}).replacen('{', " {", 1);
            set_part(&fixture, &part, false);
            "digest"
        };
        let inspected = super::inspect(fixture.dir()).unwrap();
        assert!(
            inspected.bundle.package.diagnostics.iter().any(|d| {
                d.code == super::codes::DAMAGED_ATTACHMENT_PART
                    && d.severity == rfm_ir::Severity::Error
                    && d.message.contains(detail)
                    && d.message.contains("t0001 field 3")
            }),
            "{detail}: inventory must identify the damaged part"
        );
        assert!(inspected.differs);
        assert!(
            super::open(fixture.dir())
                .unwrap_err()
                .to_string()
                .contains(detail)
        );

        let output = Fixture::new("sentinel", b"");
        let report = data::write_project(fixture.dir(), output.dir().join("project")).unwrap();
        let reason = &serde_json::to_value(report).unwrap()["tables"][0]["reasons"][0];
        assert_eq!(reason["field"], "Files");
        assert_eq!(reason["attachmentRefusal"]["kind"], "damagedPart");
        assert!(
            reason["attachmentRefusal"]["detail"]
                .as_str()
                .unwrap()
                .contains(detail)
        );
    }
}

#[test]
fn attachment_inventory_does_not_keep_decoded_parts() {
    let fixture = access::bundle("attachments");
    assert!(super::open(fixture.dir()).unwrap().attachments.is_empty());
}

#[test]
fn attachment_part_checks_counts_links_and_key_arity_with_a_fresh_digest() {
    for (case, expected) in [
        ("file removed", "file entries count"),
        ("empty parent removed", "row count"),
        ("extra parent", "row count"),
        ("populated repeated", "populated parents count"),
        ("empty repeated", "repeatedParent"),
        ("wrong key arity", "invalid canonical row"),
    ] {
        let fixture = access::bundle("attachments");
        let original = fs::read_to_string(fixture.dir().join(PART)).unwrap();
        let mut rows: Vec<Value> = original
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        let empty = rows
            .iter()
            .position(|row| row["key"] == json!(["2", "none"]))
            .unwrap();
        match case {
            "file removed" => {
                rows[0]["files"].as_array_mut().unwrap().pop().unwrap();
            }
            "empty parent removed" => {
                rows.remove(empty);
            }
            "extra parent" => rows.push(rows[empty].clone()),
            "populated repeated" => rows[empty] = rows[0].clone(),
            "empty repeated" => rows[empty]["key"] = rows[0]["key"].clone(),
            "wrong key arity" => rows[empty]["key"] = json!(["2"]),
            _ => unreachable!(),
        }
        let part = rows
            .iter()
            .map(|row| format!("{row}\n"))
            .collect::<String>();
        set_part(&fixture, &part, true);
        let reason = refused_reason(&fixture, case);
        let refusal = &reason["attachmentRefusal"];
        if case == "empty repeated" {
            assert_eq!(refusal["cause"], expected);
        } else {
            assert!(
                refusal["detail"].as_str().unwrap().contains(expected),
                "{case}: {refusal}"
            );
        }
    }
}

#[test]
fn attachment_v2_requires_a_failure_or_a_part_with_counts() {
    for part in [false, true] {
        let fixture = access::bundle("attachments");
        let mut oracle: Oracle =
            serde_json::from_slice(&fs::read(fixture.dir().join(ORACLE)).unwrap()).unwrap();
        let complex = oracle.tables[0].fields[2].complex.as_mut().unwrap();
        if part {
            complex.parent_rows = None;
            complex.entries = None;
        } else {
            complex.attachment = None;
            fs::remove_file(fixture.dir().join(PART)).unwrap();
        }
        super::write_oracle(fixture.dir(), &oracle);
        assert!(
            matches!(super::open(fixture.dir()), Err(Error::InvalidOracle)),
            "part={part}"
        );
    }
}

#[test]
fn attachment_type_code_and_kind_must_agree() {
    for alteration in ["type", "kind", "absent", "version"] {
        let fixture = access::bundle("attachments");
        let mut oracle: Oracle =
            serde_json::from_slice(&fs::read(fixture.dir().join(ORACLE)).unwrap()).unwrap();
        let field = &mut oracle.tables[0].fields[2];
        match alteration {
            "type" => field.type_code = 102,
            "kind" => {
                let complex = field.complex.as_mut().unwrap();
                complex.kind = super::super::ComplexKind::MultiValue;
                complex.attachment = None;
            }
            "absent" => field.complex = None,
            _ => oracle.version = 1,
        }
        super::write_oracle(fixture.dir(), &oracle);
        assert!(
            matches!(super::open(fixture.dir()), Err(Error::InvalidOracle)),
            "{alteration}"
        );
    }
}

#[test]
fn attachment_failure_cannot_accompany_a_complete_part() {
    let fixture = access::bundle("attachments");
    let mut oracle: Oracle =
        serde_json::from_slice(&fs::read(fixture.dir().join(ORACLE)).unwrap()).unwrap();
    oracle.tables[0].fields[2]
        .complex
        .as_mut()
        .unwrap()
        .attachment_failure = Some(super::super::AttachmentFailure::IoError);
    super::write_oracle(fixture.dir(), &oracle);
    assert!(matches!(
        super::open(fixture.dir()),
        Err(Error::InvalidOracle)
    ));
}

#[test]
fn attachment_offline_proof_uses_the_exporters_row_hash() {
    let fixture = access::bundle("attachments");
    let part = edit_part(&fixture, |row| {
        if row["key"] == json!(["1", "left"]) {
            row["files"][0]["rowSha256"] = json!("0".repeat(64));
        }
    });
    set_part(&fixture, &part, true);
    let output = Fixture::new("sentinel", b"");
    let project = output.dir().join("not-published");
    let report = data::write_project(fixture.dir(), &project).unwrap();
    assert!(
        !report.published && !project.exists(),
        "proof must not derive its expectation from SQL writer rows"
    );
    let report = serde_json::to_value(report).unwrap();
    assert_eq!(
        report["tables"][0]["reasons"],
        json!([{"code": "ACC0710", "field": "Files"}])
    );
    assert_eq!(report["differences"][0]["field"], "Files");
}

#[test]
fn attachment_unreadable_class_and_known_counts_survive_to_sql_refusal() {
    for failure in [
        json!({"cause": "engineError", "error": 3421}),
        json!({"cause": "emptyHandOver"}),
        json!({"cause": "ioError"}),
        json!({"cause": "unsupportedKey"}),
        json!({"cause": "attachmentLimit"}),
        json!({"cause": "tableUnavailable"}),
        json!({"cause": "invalidUnicode"}),
    ] {
        let fixture = access::bundle("attachments");
        let mut oracle: Oracle =
            serde_json::from_slice(&fs::read(fixture.dir().join(ORACLE)).unwrap()).unwrap();
        let complex = oracle.tables[0].fields[2].complex.as_mut().unwrap();
        complex.attachment = None;
        complex.attachment_failure = Some(serde_json::from_value(failure.clone()).unwrap());
        if failure["cause"] == "tableUnavailable" {
            complex.entries = None;
            complex.parent_rows = None;
        }
        fs::remove_file(fixture.dir().join(PART)).unwrap();
        super::write_oracle(fixture.dir(), &oracle);
        let reopened = super::open(fixture.dir()).unwrap();
        let counts = reopened.oracle.tables[0].fields[2]
            .complex
            .as_ref()
            .unwrap();
        assert_eq!(
            (counts.parent_rows, counts.entries),
            if failure["cause"] == "tableUnavailable" {
                (None, None)
            } else {
                (Some(2), Some(6))
            }
        );
        assert_eq!(
            refused_reason(&fixture, "exporter failure")["attachmentFailure"],
            failure
        );
    }
}

#[test]
fn attachment_original_files_and_non_null_metadata_reach_sql() {
    let fixture = access::bundle("attachments");
    let part = edit_part(&fixture, |row| {
        if row["key"] == json!(["1", "left"]) {
            let file = row["files"]
                .as_array_mut()
                .unwrap()
                .iter_mut()
                .find(|file| file["name"] == "packed.zip")
                .unwrap();
            file["flags"] = json!("7");
            file["timestamp"] = json!("2001-02-03T04:05:06.000");
            file["url"] = json!("https://example.invalid/invented");
            refresh_hashes(row);
        }
    });
    assert_sql_metadata(&fixture, &part);
}

fn write_parent_rows(fixture: &Fixture, oracle: &mut Oracle, parents: &[Value]) {
    let mut rows = parents
        .iter()
        .map(|parent| {
            let key = parent["key"].as_array().unwrap();
            let values = key.iter().map(text).collect::<Vec<_>>();
            (
                hash_row(&values),
                format!(
                    "{}\t{}\n",
                    key[0].as_str().unwrap(),
                    key[1].as_str().unwrap()
                ),
            )
        })
        .collect::<Vec<_>>();
    rows.sort_unstable();
    let content = rows.iter().map(|(_, row)| row.as_str()).collect::<String>();
    let hashes = rows
        .iter()
        .map(|(hash, _)| format!("{hash}\n"))
        .collect::<String>();
    fs::write(fixture.dir().join(ROWS), &content).unwrap();
    fs::write(fixture.dir().join(HASHES), &hashes).unwrap();
    let index = oracle.tables[0].rows.as_mut().unwrap();
    index.count = rows.len() as u64;
    index.sha256 = Sha256Digest::of(content.as_bytes());
    index.hashes_sha256 = Sha256Digest::of(hashes.as_bytes());
}

fn write_generated_parts(fixture: &Fixture, parents: &[Value], split: bool) {
    let mut oracle: Oracle =
        serde_json::from_slice(&fs::read(fixture.dir().join(ORACLE)).unwrap()).unwrap();
    write_parent_rows(fixture, &mut oracle, parents);
    for (field, path) in [(2, PART), (3, OTHER)] {
        let mut content = String::new();
        let mut populated = 0;
        let mut count = 0;
        for (i, parent) in parents.iter().enumerate() {
            let files = if field == 2 + usize::from(split && i % 2 == 1) {
                content.push_str(&parent.to_string());
                parent["files"].as_array().unwrap().len() as u64
            } else {
                content.push_str(&json!({"key": parent["key"], "files": []}).to_string());
                0
            };
            count += files;
            populated += u64::from(files != 0);
            content.push('\n');
        }
        fs::write(fixture.dir().join(path), &content).unwrap();
        let complex = oracle.tables[0].fields[field].complex.as_mut().unwrap();
        complex.entries = Some(count);
        complex.parent_rows = Some(populated);
        complex.attachment.as_mut().unwrap().sha256 = Sha256Digest::of(content.as_bytes());
    }
    super::write_oracle(fixture.dir(), &oracle);
}

fn invented_parent(id: usize, sizes: impl IntoIterator<Item = usize>) -> Value {
    let files = sizes.into_iter().map(|size| json!({
                "name": "invented.bin", "type": "bin", "flags": null, "timestamp": null, "url": null,
                "bytes": STANDARD.encode(vec![0_u8; size]),
            })).collect::<Vec<_>>();
    let mut parent = json!({"key": [id.to_string(), "limit"], "files": files});
    refresh_hashes(&mut parent);
    parent
}

fn limit_project(parents: Vec<Value>, accepted: bool, case: &str) {
    let fixture = access::bundle("attachments");
    let expected = parents
        .iter()
        .map(|parent| parent["files"].as_array().unwrap().len())
        .sum::<usize>();
    write_generated_parts(&fixture, &parents, case == "shared table bytes");
    if accepted {
        let output = Fixture::new("sentinel", b"");
        let report = data::write_project(fixture.dir(), output.dir().join("project")).unwrap();
        assert!(report.published, "{case}: {report:?}");
        assert_eq!(
            serde_json::to_value(report).unwrap()["counts"]["attachmentRowsProved"],
            expected,
            "{case}"
        );
    } else {
        refuse(&fixture, case);
    }
}

#[test]
fn attachment_file_and_table_payload_limits_in_sql_project() {
    for over in [0, 1] {
        let size = attachment::FILE_BYTES;
        limit_project(
            vec![invented_parent(1, [size + over])],
            over == 0,
            "file bytes",
        );
        let mut parents = (1..=attachment::TABLE_BYTES / (4 * size))
            .map(|id| invented_parent(id, [size; 4]))
            .collect::<Vec<_>>();
        if over != 0 {
            parents.push(invented_parent(parents.len() + 1, [over]));
        }
        limit_project(parents, over == 0, "table bytes");
    }
}

#[test]
fn attachment_table_budget_is_shared_across_fields() {
    let size = attachment::FILE_BYTES;
    let mut parents = (1..=attachment::TABLE_BYTES / (4 * size))
        .map(|id| invented_parent(id, [size; 4]))
        .collect::<Vec<_>>();
    // The ninth parent's byte is in Files; processing Other then crosses the shared budget.
    parents.push(invented_parent(parents.len() + 1, [1]));
    limit_project(parents, false, "shared table bytes");
}

#[test]
fn attachment_entry_and_encoded_parent_limits_in_sql_project() {
    let size = attachment::FILE_BYTES;
    let mut parent = invented_parent(1, [size; 5]);
    parent["files"][4]["url"] = json!("");
    let available = v1::MAX_ROW_BYTES - 1 - parent.to_string().len();
    for over in [0, 1] {
        limit_project(
            vec![invented_parent(
                1,
                std::iter::repeat_n(0, attachment::TABLE_ENTRIES + over),
            )],
            over == 0,
            "entries",
        );
        parent["files"][4]["url"] = json!("x".repeat(available + over));
        refresh_hashes(&mut parent);
        limit_project(vec![parent.clone()], over == 0, "parent row bytes");
    }
    limit_project(
        vec![invented_parent(1, [size; 6])],
        false,
        "six full-size files on one parent",
    );
}

#[test]
fn attachment_parent_keys_that_collide_after_sql_folding_are_refused() {
    for equivalent in ["SAME", "same "] {
        let mut left = invented_parent(1, [1]);
        let mut right = invented_parent(1, [1]);
        left["key"][1] = json!("same");
        right["key"][1] = json!(equivalent);
        refresh_hashes(&mut left);
        refresh_hashes(&mut right);
        let fixture = access::bundle("attachments");
        write_generated_parts(&fixture, &[left, right], false);
        let output = Fixture::new("sentinel", b"");
        let project = output.dir().join("not-published");
        let report = data::write_project(fixture.dir(), &project).unwrap();
        assert!(!report.published && !project.exists());
        let report = serde_json::to_value(report).unwrap();
        assert_eq!(
            report["tables"][0]["reasons"],
            json!(["Files", "Other"].map(|field| json!({
                "code": "ACC0702", "field": field, "attachmentRefusal": {
                    "kind": "converter", "cause": "invalidParentKeys"
                }
            })))
        );
    }
}

#[test]
fn attachment_empty_children_report_zero_proved_rows() {
    limit_project(vec![invented_parent(1, [])], true, "empty child tables");
}

fn assert_sql_metadata(fixture: &Fixture, part: &str) {
    set_part(fixture, part, true);
    let output = Fixture::new("sentinel", b"");
    let project = output.dir().join("project");
    let report = data::write_project(fixture.dir(), &project).unwrap();
    assert!(report.published, "{report:?}");
    let script = fs::read_to_string(project.join("Script.PostDeployment.sql")).unwrap();
    let literals = script
        .lines()
        .filter(|line| line.contains("INSERT INTO [dbo].[Documents__"))
        .map(|line| {
            let (_, hex) = line.rsplit_once(", 0x").unwrap();
            let digits = hex.strip_suffix(");").unwrap().as_bytes();
            Sha256Digest::of(
                &digits
                    .chunks_exact(2)
                    .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
                    .collect::<Vec<_>>(),
            )
        })
        .collect::<Vec<_>>();
    let expected = [
        "left/all-bytes.bin",
        "left/blocks.bmp",
        "left/packed.zip",
        "left/repeat.txt",
        "right/repeat.txt",
        "right/文🧪.txt",
        "right/empty.txt",
    ];
    let original_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../testkit/fixtures/access/attachments/originals");
    assert_eq!(
        literals,
        expected.map(|file| Sha256Digest::of(&fs::read(original_dir.join(file)).unwrap()))
    );
    assert!(script.contains("N'packed.zip', N'zip', 7,"));
    assert!(script.contains("2001-02-03T04:05:06.000"));
    assert!(script.contains("N'https://example.invalid/invented'"));
    let ddl = fs::read_to_string(project.join("Tables/t0001-a3.sql")).unwrap();
    assert!(ddl.contains("[parent_key_1] int NOT NULL"));
    assert!(ddl.contains("[parent_key_2] nvarchar(12) NOT NULL"));
    assert!(ddl.contains("[file_bytes] varbinary(max) NOT NULL"));
    assert!(
        ddl.contains("PRIMARY KEY ([parent_key_1] ASC, [parent_key_2] DESC, [occurrence] ASC)")
    );
    assert!(ddl.contains(
        "FOREIGN KEY ([parent_key_1], [parent_key_2]) REFERENCES [dbo].[Documents] ([Id], [Label])"
    ));
}
