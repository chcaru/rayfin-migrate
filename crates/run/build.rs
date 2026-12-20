//! Digests the rules of each gate whose outcome a truth row carries forward (`src/rules_sets.rs`)
//! into `$OUT_DIR/rules.rs`, which `rfm_run::rules::BUILT` includes: a rebuild that touches no
//! listed file keeps every digest, and a change to one changes its gate's digest alone.

use std::path::PathBuf;

include!("src/rules_sets.rs");

fn main() {
    let manifest = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap_or_default());
    let root = manifest.join("../..");
    println!("cargo:rerun-if-changed=src/rules_sets.rs");
    let mut out = String::from("&[\n");
    for (gate, files) in RULE_SETS {
        for file in *files {
            println!("cargo:rerun-if-changed={}", root.join(file).display());
        }
        let digest = rules_digest(&root, files)
            .unwrap_or_else(|e| panic!("cannot digest the rules of {gate}: {e}"));
        out.push_str(&format!("    ({gate:?}, {digest:?}),\n"));
    }
    out.push_str("]\n");
    let path = PathBuf::from(std::env::var_os("OUT_DIR").unwrap_or_default()).join("rules.rs");
    std::fs::write(&path, out).unwrap_or_else(|e| panic!("cannot write {}: {e}", path.display()));
}
