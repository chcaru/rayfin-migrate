//! Opt-in form assembly check. Set `RFM_ACCESS_BUDGET_SAMPLE` to a local template and
//! `RFM_ACCESS_SAMPLE_ENGINE` to its independently recorded engine file. Set neither to
//! print a skip. It prints counts, not source identities, values or diagnostic messages.

#![allow(clippy::disallowed_types, reason = "the test counts diagnostic codes")]

use std::{
    collections::BTreeMap,
    env,
    fs::File,
    io::{self, BufReader, Write},
    process::Command,
};

use rfm_access::forms::{AssemblyError, Sources, assemble};
use rfm_access::inventory::InventoryEntry;
use rfm_access::{Limits, read_inventory};
use rfm_ir::DiagnosticCode;

const PACKAGE: &str = "RFM_ACCESS_BUDGET_SAMPLE";
const ENGINE: &str = "RFM_ACCESS_SAMPLE_ENGINE";

#[test]
fn local_sample_reports_a_visible_skip() {
    let exe = env::current_exe().unwrap_or_else(|_| panic!("cannot locate sample test binary"));
    let output = Command::new(exe)
        .args(["--exact", "local_sample_form_assembly"])
        .env_remove(PACKAGE)
        .env_remove(ENGINE)
        .output()
        .unwrap_or_else(|_| panic!("cannot run sample test binary"));
    assert!(output.status.success(), "missing sample paths should pass");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.lines().any(|line| {
            line.starts_with("SKIPPED corpus test (skip 1 in this test binary): ")
                && line.contains(PACKAGE)
                && line.contains(ENGINE)
        }),
        "expected the visible sample skip naming both variables; stderr was {stderr:?}"
    );
}

#[test]
fn local_sample_form_assembly() {
    let (package, engine) = match (env::var_os(PACKAGE), env::var_os(ENGINE)) {
        (None, None) => {
            // Write past libtest's capture so the skip is visible in passing runs.
            let _ignored = writeln!(
                io::stderr().lock(),
                "SKIPPED corpus test (skip 1 in this test binary): set {PACKAGE} and {ENGINE} to run the local Access forms sample."
            );
            return;
        }
        (None, Some(_)) => panic!("set {PACKAGE} when setting {ENGINE}"),
        (Some(_), None) => panic!("set {ENGINE} when setting {PACKAGE}"),
        (Some(package), Some(engine)) => (package, engine),
    };
    let template = File::open(package).unwrap_or_else(|_| panic!("cannot open sample package"));
    let read = read_inventory(template, "sample.accdt", &Limits::default())
        .unwrap_or_else(|_| panic!("cannot read sample inventory"));
    let engine = File::open(engine).unwrap_or_else(|_| panic!("cannot open sample engine record"));
    let sources = serde_json::from_reader::<_, Sources>(BufReader::new(engine))
        .unwrap_or_else(|_| panic!("cannot read sample engine metadata"))
        .with_package("sample");
    let inventory = &read.inventory;
    let (mut inputs, mut unread, mut unknown, mut unsupported) = (0, 0, 0, 0);
    let mut diagnostics = BTreeMap::<DiagnosticCode, usize>::new();
    for item in &inventory.forms {
        let InventoryEntry::Read(form) = item else {
            unread += 1;
            continue;
        };
        let host = form.name.as_str();
        match (
            assemble(inventory, &sources, &[host]),
            assemble(inventory, &sources, &[host]),
        ) {
            (Ok(first), Ok(second)) => {
                assert!(
                    first
                        .forms
                        .iter()
                        .any(|form| form.source.segments().eq(std::iter::once(host))),
                    "sample input does not contain its host"
                );
                let to_bytes = |input| {
                    serde_json::to_vec(input)
                        .unwrap_or_else(|_| panic!("cannot serialize sample form input"))
                };
                assert!(
                    to_bytes(&first) == to_bytes(&second),
                    "sample input is not stable"
                );
                inputs += 1;
                for diagnostic in first.diagnostics.iter() {
                    *diagnostics.entry(diagnostic.code.clone()).or_default() += 1;
                }
            }
            (Err(AssemblyError::UnknownForm(one)), Err(AssemblyError::UnknownForm(two))) => {
                assert!(
                    !one.is_empty() && one == two,
                    "sample refusal is not stable"
                );
                unknown += 1;
            }
            (Err(AssemblyError::Unsupported(one)), Err(AssemblyError::Unsupported(two))) => {
                assert!(
                    !one.is_empty() && one == two,
                    "sample refusal is not stable"
                );
                unsupported += 1;
            }
            _ => panic!("sample form assembly failed without a stable named refusal"),
        }
    }
    let forms = inventory.forms.len();
    assert!(inputs > 0, "sample produced no form input");
    assert_eq!(
        forms,
        inputs + unread + unknown + unsupported,
        "unaccounted sample forms"
    );
    println!(
        "forms={forms} inputs={inputs} unread={unread} unknownForm={unknown} unsupported={unsupported}"
    );
    for (code, count) in diagnostics {
        assert!(
            code.prefix() == "ACC",
            "unexpected diagnostic code in sample form input"
        );
        println!("{}={count}", code.as_str());
    }
}
