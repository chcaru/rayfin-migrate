//! End-to-end tests of the `rayfin-migrate` binary: the JSON on stdout, the exit codes and the
//! messages on stderr.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test helpers may panic"
)]

use std::path::Path;
use std::process::{Command, Output};

use rfm_testkit::{Fixture, SYNTHETIC_SOURCE_BUILD, SYNTHETIC_VERSION, TwbxBuilder, workbook_xml};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

fn rayfin_migrate(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_rayfin-migrate"))
        .args(args)
        .output()
        .expect("cannot run rayfin-migrate")
}

fn inspect(path: &Path) -> Output {
    rayfin_migrate(&["inspect", path.to_str().expect("UTF-8 temp path")])
}

fn stdout_json(output: &Output) -> Value {
    assert!(
        output.status.success(),
        "exit {:?}, stderr: {}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).expect("stdout must be JSON")
}

fn sha256_hex(path: &Path) -> String {
    Sha256::digest(std::fs::read(path).unwrap())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn content_sha256(path: &Path) -> String {
    let file = std::fs::File::open(path).unwrap();
    rfm_tableau::content_sha256(file, "input", &rfm_tableau::Limits::default()).unwrap()
}

#[test]
fn inspect_prints_json_for_a_packaged_workbook() {
    let xml = workbook_xml(SYNTHETIC_VERSION, SYNTHETIC_SOURCE_BUILD);
    let fixture = TwbxBuilder::new()
        .file("Book.twb", xml.clone())
        .file("Data/Extracts/a.hyper", vec![0_u8; 32])
        .directory("Image/")
        .file("Image/x.PNG", vec![1_u8; 4])
        .file("Image/y.png", vec![2_u8; 4])
        .file("Data/README", "synthetic")
        .write_temp("book.twbx");

    let output = inspect(fixture.path());
    assert_eq!(
        stdout_json(&output),
        json!({
            "fileName": "book.twbx",
            "sha256": sha256_hex(fixture.path()),
            "contentSha256": content_sha256(fixture.path()),
            "packaged": true,
            "twbBytes": xml.len(),
            "workbook": { "version": SYNTHETIC_VERSION, "sourceBuild": SYNTHETIC_SOURCE_BUILD },
            "assets": { "count": 4, "byExtension": { "": 1, "hyper": 1, "png": 2 } },
        })
    );
    assert!(output.stderr.is_empty());
}

#[test]
fn inspect_prints_json_for_a_plain_workbook_without_root_attributes() {
    let fixture = Fixture::new("Book.twb", b"<workbook><worksheets/></workbook>");
    let report = stdout_json(&inspect(fixture.path()));
    assert_eq!(report["packaged"], false);
    assert_eq!(report["contentSha256"], report["sha256"]);
    assert_eq!(report["workbook"], json!({}));
    assert_eq!(report["assets"], json!({ "count": 0, "byExtension": {} }));
}

#[test]
fn inspect_fails_with_an_error_on_stderr_only() {
    for (name, contents) in [
        ("garbage.twbx", b"definitely not a workbook".as_slice()),
        ("other-root.twb", b"<document/>".as_slice()),
        ("broken.twb", b"<workbook>".as_slice()),
    ] {
        let fixture = Fixture::new(name, contents);
        let output = inspect(fixture.path());
        assert_eq!(output.status.code(), Some(1), "{name}");
        assert!(output.stdout.is_empty(), "{name}: stdout must stay empty");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.starts_with("error: "), "{name}: {stderr}");
    }
}

#[test]
fn version_flag_prints_the_package_version_and_the_builds_commit() {
    let output = rayfin_migrate(&["--version"]);
    assert!(output.status.success());
    let commit = env!("RFM_BUILD_COMMIT");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).trim(),
        format!("rayfin-migrate {} ({commit})", env!("CARGO_PKG_VERSION"))
    );
    // The commit as every scorecard's `tool.commit` has it, and no timestamp.
    let sha = commit.strip_suffix("-dirty").unwrap_or(commit);
    assert!(
        sha == "unknown" || (sha.len() >= 7 && sha.chars().all(|c| c.is_ascii_hexdigit())),
        "{commit}"
    );
}

#[test]
fn inspect_reads_every_corpus_workbook() {
    let lock = rfm_testkit::corpus::Lock::load(&rfm_testkit::corpus::lock_path()).unwrap();
    for (id, path) in rfm_testkit::corpus::all() {
        let report = stdout_json(&inspect(&path));
        assert_eq!(report["packaged"], true, "{id}");
        assert!(report["workbook"]["version"].is_string(), "{id}");
        assert_eq!(report["sha256"], sha256_hex(&path), "{id}");
        let pinned = rfm_testkit::corpus::lock_digest(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(
            lock.content_sha256(&id),
            Some(pinned.sha256.as_str()),
            "{id}"
        );
        let content = rfm_tableau::content_sha256(
            std::fs::File::open(&path).unwrap(),
            &id,
            &rfm_tableau::Limits::default(),
        )
        .unwrap();
        assert_eq!(
            report["contentSha256"].as_str(),
            Some(content.as_str()),
            "{id}"
        );
    }
}
