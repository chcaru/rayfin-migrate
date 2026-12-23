// The source files for G1, tooltips and domains, by gate and relative to the workspace root.
// G4a, live data and the truth class derived
// from them are not fingerprinted: the generated-coordinate hold can change that class without
// changing the print.
// Read twice: by the build script, which
// digests them into the program (`rules::BUILT`), and by `rules`, whose tests check that the
// digests describe the sources and that no G1 module is left out. Plain comments only: this
// file is `include!`d.
//
// A file belongs here when a change to it can change a verdict on the same inputs: how the
// rows are read, compared, held or classed. Files that only produce the inputs (the planner,
// the query text, the data path's transport) do not: what they produce is printed apart
// (`rfm_run::judged`). Test modules in their own files are left out; a file's inline tests are
// in its digest, which can only make a row stale too often, never too rarely.

/// The rules of each gate, by gate.
pub const RULE_SETS: &[(&str, &[&str])] = &[
    (
        "g1",
        &[
            "crates/ir/src/gates/cell.rs",
            "crates/ir/src/gates/g1.rs",
            "crates/ir/src/gates/temporal.rs",
            "crates/pipeline/src/candidate.rs",
            "crates/pipeline/src/geo.rs",
            "crates/validate/src/gates/g1/diagnose.rs",
            "crates/validate/src/gates/g1/geo.rs",
            "crates/validate/src/gates/g1/layer_null.rs",
            "crates/validate/src/gates/g1/matching.rs",
            "crates/validate/src/gates/g1/mod.rs",
            "crates/validate/src/gates/g1/normalize.rs",
            "crates/validate/src/gates/g1/plan.rs",
            "crates/validate/src/oracle/layers.rs",
        ],
    ),
    (
        "tooltips",
        &[
            "crates/validate/src/gates/evidence/mod.rs",
            "crates/validate/src/gates/evidence/text.rs",
            "crates/validate/src/gates/evidence/tooltip.rs",
        ],
    ),
    ("domains", &["crates/pipeline/src/domains.rs"]),
];

/// The digest of one gate's rules: the SHA-256, in lower-case hex, of each file's path (as
/// listed) and contents (line endings made LF), length-prefixed, in path order. Neither where
/// the workspace is nor when it was read enters it.
///
/// # Errors
///
/// When a listed file cannot be read: a rule file renamed or removed must be listed anew.
pub fn rules_digest(root: &std::path::Path, files: &[&str]) -> std::io::Result<String> {
    use sha2::Digest as _;
    let mut sorted: Vec<&str> = files.to_vec();
    sorted.sort_unstable();
    sorted.dedup();
    let mut hash = sha2::Sha256::new();
    hash.update(b"rfm-rules 1\n");
    for file in sorted {
        let bytes = std::fs::read(root.join(file))?;
        let text: Vec<u8> = {
            let mut out = Vec::with_capacity(bytes.len());
            let mut i = 0;
            while i < bytes.len() {
                if bytes[i] == b'\r' && bytes.get(i + 1) == Some(&b'\n') {
                    i += 1;
                    continue;
                }
                out.push(bytes[i]);
                i += 1;
            }
            out
        };
        hash.update((file.len() as u64).to_le_bytes());
        hash.update(file.as_bytes());
        hash.update((text.len() as u64).to_le_bytes());
        hash.update(&text);
    }
    Ok(hash
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}
