use super::*;
use std::{collections::BTreeSet, fs, path::Path};

fn modules(root: &Path) -> Vec<std::path::PathBuf> {
    let mut files = vec![];
    for entry in fs::read_dir(root).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_stem().unwrap().to_str().unwrap();
        if name == "tests" || name.ends_with("_tests") {
            continue;
        }
        if path.is_dir() {
            files.extend(modules(&path));
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            files.push(path);
        }
    }
    files
}

#[test]
fn live_print_covers_independently_discovered_modules() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let scope = [
        ("cli", &["power_bi"][..]),
        (
            "fabric",
            &[
                "arrow",
                "attestation",
                "auth",
                "dax_requests",
                "http",
                "quota",
                "fabric/attestation",
                "powerbi/attestation",
            ][..],
        ),
        (
            "powerbi",
            &["comparison", "model", "produce", "revision"][..],
        ),
    ];
    let listed: BTreeSet<_> = manifest().into_iter().map(|(name, _)| name).collect();
    for path in [
        "crates/cli/src/run.rs",
        "crates/fabric/src/dax.rs",
        "crates/fabric/src/environment.rs",
        "crates/fabric/src/fabric.rs",
        "crates/fabric/src/lz4.rs",
        "crates/fabric/src/powerbi.rs",
        "crates/powerbi/src/budget.rs",
        "crates/powerbi/src/dax_token.rs",
        "crates/powerbi/src/decode.rs",
        "crates/powerbi/src/json.rs",
        "crates/powerbi/src/limits.rs",
        "crates/powerbi/src/tmdl.rs",
    ] {
        assert!(
            root.join(path).is_file() && listed.contains(path),
            "live standalone input not fingerprinted: {path}"
        );
    }
    for (krate, families) in scope {
        for family in families {
            let dir = root.join(format!("crates/{krate}/src/{family}"));
            for path in modules(&dir).into_iter().chain([dir.with_extension("rs")]) {
                let path = path
                    .strip_prefix(&root)
                    .unwrap()
                    .to_str()
                    .unwrap()
                    .replace('\\', "/");
                assert!(
                    listed.contains(path.as_str()),
                    "live module not fingerprinted: {path}"
                );
            }
        }
    }
}

#[test]
fn changing_each_live_rule_input_changes_only_the_live_print() {
    let offline = rfm_run::rules::report_rules_print(OFFLINE_RULES);
    let live = live_print();
    let manifest = manifest();
    assert_eq!(live, rfm_run::rules::report_rules_print(&manifest));
    assert_ne!(live, offline);
    for (i, (name, data)) in manifest.iter().enumerate() {
        let mut bytes = data.to_vec();
        bytes.push(b'\n');
        let mut changed = manifest.clone();
        changed[i].1 = &bytes;
        assert_ne!(
            rfm_run::rules::report_rules_print(&changed),
            live,
            "omitted {name}"
        );
        let inherited: Vec<_> = changed
            .iter()
            .copied()
            .filter(|(p, _)| OFFLINE_RULES.iter().any(|(q, _)| q == p))
            .collect();
        assert_eq!(
            rfm_run::rules::report_rules_print(&inherited) == offline,
            i >= OFFLINE_RULES.len(),
            "offline fingerprint isolation for {name}"
        );
    }
}
