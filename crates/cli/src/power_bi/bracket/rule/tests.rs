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

/// Source files that cannot change a live comparison, each with its reason.
const EXEMPT: &[(&str, &str)] = &[
    ("crates/fabric/src/bind.rs", "Tableau data deployment"),
    (
        "crates/fabric/src/capacity.rs",
        "waits of item creation and jobs",
    ),
    (
        "crates/fabric/src/error.rs",
        "error types and text; the live reads hold in their own files",
    ),
    ("crates/fabric/src/g0.rs", "Tableau data deployment"),
    ("crates/fabric/src/inventory.rs", "Tableau data deployment"),
    ("crates/fabric/src/lib.rs", "module list"),
    ("crates/fabric/src/livy.rs", "Tableau data deployment"),
    (
        "crates/fabric/src/marker.rs",
        "job markers; no live read starts a job",
    ),
    ("crates/fabric/src/model.rs", "Tableau data deployment"),
    (
        "crates/fabric/src/notebook/mod.rs",
        "Tableau data deployment",
    ),
    ("crates/fabric/src/onelake.rs", "Tableau data deployment"),
    (
        "crates/fabric/src/redact.rs",
        "error text of ordinary requests",
    ),
    ("crates/fabric/src/stage.rs", "Tableau data deployment"),
    ("crates/fabric/src/statistics.rs", "Tableau data deployment"),
    ("crates/fabric/src/testing.rs", "compiled only for tests"),
    ("crates/powerbi/src/lib.rs", "module list"),
    (
        "crates/powerbi/src/read/reference_units.rs",
        "compiled only for tests",
    ),
];

/// This walk does not check other crates, files that are not Rust, or shipped
/// modules named `tests` or ending in `_tests`.
#[test]
fn live_print_covers_independently_discovered_modules() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let listed: BTreeSet<_> = manifest().into_iter().map(|(name, _)| name).collect();
    let exempt: BTreeSet<_> = EXEMPT.iter().map(|(name, _)| *name).collect();
    let mut found = BTreeSet::from([
        "crates/cli/src/power_bi.rs".to_owned(),
        "crates/cli/src/run.rs".to_owned(),
    ]);
    for dir in [
        "crates/cli/src/power_bi",
        "crates/fabric/src",
        "crates/powerbi/src",
    ] {
        for path in modules(&root.join(dir)) {
            let path = path.strip_prefix(&root).unwrap().to_str().unwrap();
            found.insert(path.replace('\\', "/"));
        }
    }
    for path in &found {
        assert!(
            listed.contains(path.as_str()) != exempt.contains(path.as_str()),
            "list this source file in LIVE or, with a reason, in EXEMPT, not in both: {path}"
        );
    }
    for (path, why) in EXEMPT {
        assert!(
            found.contains(*path) && !why.is_empty(),
            "stale or unexplained exemption: {path}"
        );
    }
}

#[test]
fn offline_print_covers_independently_discovered_modules() {
    let dir = "crates/powerbi/src";
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let offline: BTreeSet<_> = OFFLINE_RULES.iter().map(|(name, _)| *name).collect();
    let live: BTreeSet<_> = LIVE.iter().map(|(name, _)| *name).collect();
    let live_only = BTreeSet::from([
        "crates/powerbi/src/comparison/count.rs",
        "crates/powerbi/src/model/attested.rs",
        "crates/powerbi/src/revision.rs",
        "crates/powerbi/src/revision/definitions.rs",
    ]);
    let exempt: BTreeSet<_> = EXEMPT
        .iter()
        .map(|(name, _)| *name)
        .filter(|name| name.starts_with("crates/powerbi/src/"))
        .collect();
    let found: BTreeSet<_> = modules(&root.join(dir))
        .into_iter()
        .map(|path| {
            path.strip_prefix(&root)
                .unwrap()
                .to_str()
                .unwrap()
                .replace('\\', "/")
        })
        .collect();
    for path in &found {
        let name = path.as_str();
        let category = (
            offline.contains(name),
            live.contains(name),
            live_only.contains(name),
            exempt.contains(name),
        );
        assert!(
            matches!(
                category,
                (true, false, false, false)
                    | (false, true, true, false)
                    | (false, false, false, true)
            ),
            "expected one offline, named live-only, or exempt source file: {name}"
        );
    }
    for name in offline
        .iter()
        .chain(&live_only)
        .chain(&exempt)
        .copied()
        .filter(|name| name.starts_with("crates/powerbi/src/"))
    {
        assert!(found.contains(name), "stale offline classification: {name}");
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

#[test]
fn strict_returned_part_pins_are_a_live_only_rule_input() {
    let path = "crates/powerbi/src/revision/definitions/first-sample.tsv";
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let table = fs::read(root.join(path)).unwrap();
    let live = manifest();
    assert_eq!(
        live.iter()
            .filter(|(name, _)| *name == path)
            .map(|(_, bytes)| *bytes)
            .collect::<Vec<_>>(),
        [&table[..]]
    );
    assert!(!OFFLINE_RULES.iter().any(|(name, _)| *name == path));
    let original = rfm_run::rules::report_rules_print(&live);
    let offline = rfm_run::rules::report_rules_print(OFFLINE_RULES);
    let mut table = table;
    let byte = table.iter().position(|&b| b == b'\t').unwrap() + 1;
    table[byte] = if table[byte] == b'0' { b'1' } else { b'0' };
    let changed = live
        .iter()
        .map(|&(name, data)| (name, if name == path { table.as_slice() } else { data }))
        .collect::<Vec<_>>();
    assert_ne!(rfm_run::rules::report_rules_print(&changed), original);
    let inherited = changed
        .into_iter()
        .filter(|(name, _)| OFFLINE_RULES.iter().any(|(offline, _)| offline == name))
        .collect::<Vec<_>>();
    assert_eq!(rfm_run::rules::report_rules_print(&inherited), offline);
}
