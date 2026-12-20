//! Tests of the `rayfin-migrate fabric model` and `fabric dax` commands that need no Fabric
//! workspace: argument and input errors, which are reported before any request is sent. The
//! live paths are covered by the ignored tests in `crates/fabric/tests/model.rs`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test helpers may panic"
)]

use std::process::{Command, Output};

use rfm_testkit::Fixture;

/// A workspace id that is never contacted: every case fails before a request.
const WORKSPACE: &str = "00000000-0000-4000-8000-000000000000";

fn fabric(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_rayfin-migrate"))
        .arg("fabric")
        .args(args)
        // Never use a real token in these tests.
        .env("RFM_FABRIC_TOKEN", "not-a-token")
        .env_remove("RFM_FABRIC_WORKSPACE_ID")
        .output()
        .expect("cannot run rayfin-migrate")
}

fn assert_fails(output: &Output, code: i32, expected: &str) {
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(code), "stderr: {stderr}");
    assert!(output.stdout.is_empty(), "nothing on stdout on failure");
    assert!(stderr.contains(expected), "stderr: {stderr}");
}

#[test]
fn dax_needs_exactly_one_query_source() {
    assert_fails(
        &fabric(&["dax", "rfm_spike_model_x", "--workspace", WORKSPACE]),
        2,
        "--query",
    );
    assert_fails(
        &fabric(&[
            "dax",
            "rfm_spike_model_x",
            "--query",
            "EVALUATE {1}",
            "--query-file",
            "q.dax",
            "--workspace",
            WORKSPACE,
        ]),
        2,
        "cannot be used with",
    );
}

#[test]
fn dax_rejects_an_unknown_column_type() {
    let output = fabric(&[
        "dax",
        "rfm_spike_model_x",
        "--query",
        "EVALUATE {1}",
        "--type",
        "[Value]=money",
        "--workspace",
        WORKSPACE,
    ]);
    assert_fails(&output, 2, "unknown type `money`");
}

#[test]
fn dax_reports_a_missing_query_file() {
    let fixture = Fixture::new("placeholder.txt", b"");
    let missing = fixture.dir().join("missing.dax");
    let output = fabric(&[
        "dax",
        "rfm_spike_model_x",
        "--query-file",
        missing.to_str().unwrap(),
        "--workspace",
        WORKSPACE,
    ]);
    assert_fails(&output, 1, "cannot read");
}

#[test]
fn model_names_must_carry_the_prefix() {
    let fixture = Fixture::new("definition.pbism", b"{}");
    let dir = fixture.dir().to_str().unwrap();
    assert_fails(
        &fabric(&[
            "model",
            "deploy",
            dir,
            "--name",
            "my_model",
            "--workspace",
            WORKSPACE,
        ]),
        1,
        "rfm_spike_model_",
    );
    assert_fails(
        &fabric(&[
            "model",
            "from-staging",
            "--staging-id",
            "lod",
            "--name",
            "lod_model",
            "--workspace",
            WORKSPACE,
        ]),
        1,
        "rfm_spike_model_",
    );
}

#[test]
fn deploy_needs_a_tmdl_folder() {
    let fixture = Fixture::new("model.tmdl", b"model Model");
    let output = fabric(&[
        "model",
        "deploy",
        fixture.dir().to_str().unwrap(),
        "--name",
        "rfm_spike_model_x",
        "--workspace",
        WORKSPACE,
    ]);
    assert_fails(&output, 1, "definition.pbism");
}

#[test]
fn from_staging_needs_its_arguments() {
    assert_fails(
        &fabric(&["model", "from-staging", "--name", "rfm_spike_model_x"]),
        2,
        "--staging-id",
    );
}

#[test]
fn clean_needs_a_prefix_and_an_age_with_a_unit() {
    assert_fails(&fabric(&["clean", "--workspace", WORKSPACE]), 2, "--prefix");
    assert_fails(
        &fabric(&["clean", "--prefix", " ", "--workspace", WORKSPACE]),
        1,
        "must not be empty",
    );
    assert_fails(
        &fabric(&[
            "clean",
            "--prefix",
            "rfm_w_",
            "--older-than",
            "7",
            "--workspace",
            WORKSPACE,
        ]),
        2,
        "no unit",
    );
}
