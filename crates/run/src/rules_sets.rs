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
    let mut sorted: Vec<&str> = files.to_vec();
    sorted.sort_unstable();
    sorted.dedup();
    digest(sorted.into_iter().map(|file| {
        std::fs::read(root.join(file)).map(|bytes| (file, bytes))
    }))
}

/// The report's separate digest of the reference comparison, verdict settlement and source
/// rules, alongside the existing G1 digest. The source supplies workspace-relative names and
/// embedded bytes; no checkout is required to run it.
#[must_use]
pub fn report_rules_print(source: &[(&str, &[u8])]) -> String {
    let shared = [
        (
            "crates/ir/src/gates/report.rs",
            include_bytes!("../../ir/src/gates/report.rs").as_slice(),
        ),
        ("crates/run/src/score.rs", include_bytes!("score.rs").as_slice()),
        (
            "crates/validate/src/reference.rs",
            include_bytes!("../../validate/src/reference.rs").as_slice(),
        ),
    ];
    let mut files = Vec::with_capacity(source.len() + shared.len());
    files.extend(shared);
    files.extend_from_slice(source);
    files.sort_unstable();
    files.dedup();
    let Ok(print) = digest(files.into_iter().map(Ok::<_, std::convert::Infallible>));
    print
}

fn digest<'a, B: AsRef<[u8]>, E>(
    files: impl IntoIterator<Item = Result<(&'a str, B), E>>,
) -> Result<String, E> {
    use sha2::Digest as _;
    let mut hash = sha2::Sha256::new();
    hash.update(b"rfm-rules 1\n");
    for file in files {
        let (path, bytes) = file?;
        let bytes = bytes.as_ref();
        let text: Vec<_> = bytes
            .iter()
            .enumerate()
            .filter_map(|(i, &b)| (b != b'\r' || bytes.get(i + 1) != Some(&b'\n')).then_some(b))
            .collect();
        hash.update((path.len() as u64).to_le_bytes());
        hash.update(path.as_bytes());
        hash.update((text.len() as u64).to_le_bytes());
        hash.update(&text);
    }
    Ok(hash
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}
