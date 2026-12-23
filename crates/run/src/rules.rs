//! The rules that judge a verdict carried forward, by gate: a digest of each gate's own source
//! files, made when the program is built (`build.rs`, `rules_sets.rs`), so that a truth row
//! can say which version of its gates judged it and a later tool can tell when it would judge
//! the same inputs otherwise (`docs/spikes/waves.md`, "Stale rows").
//!
//! A rebuild that touches none of a gate's files keeps its digest: what the gate judged is
//! still current. A change to one of them (a tolerance, a rule that holds a worksheet, how a
//! cell is read) changes that digest, and every row judged by the gate under the old one is
//! stale on [`crate::judged::Part::Rules`]. The digests hold no path and no time.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::util::sha256;

include!("rules_sets.rs");

/// Each gate's digest as this program was built, in [`RULE_SETS`]' order.
pub const BUILT: &[(&str, &str)] = include!(concat!(env!("OUT_DIR"), "/rules.rs"));

/// The file a census writes beside each workbook's runs with the rules of the program it ran
/// (`<census>/runs/<workbook>/rules.json`), as `gate rules` prints them.
pub const RULES_FILE: &str = "rules.json";

/// The version of [`RulesFile`].
pub const RULES_FILE_VERSION: u32 = 1;

/// The rules a program judges with, as `gate rules` prints them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RulesFile {
    /// [`RULES_FILE_VERSION`].
    pub version: u32,
    /// Each gate's digest.
    pub rules: BTreeMap<String, String>,
    /// Their [`print`].
    pub print: String,
}

impl RulesFile {
    /// This program's.
    #[must_use]
    pub fn this_program() -> Self {
        let rules = digests();
        let print = print(&rules).unwrap_or_default();
        Self {
            version: RULES_FILE_VERSION,
            rules,
            print,
        }
    }
}

/// This program's digests, by gate.
#[must_use]
pub fn digests() -> BTreeMap<String, String> {
    BUILT
        .iter()
        .map(|(gate, digest)| ((*gate).to_owned(), (*digest).to_owned()))
        .collect()
}

/// The short print (16 hex digits) of a set of digests, as a truth row records the rules it was
/// judged under: equal exactly when the same gates have the same digests. `None` when there is
/// none (a scorecard written before they were recorded).
#[must_use]
pub fn print(rules: &BTreeMap<String, String>) -> Option<String> {
    if rules.is_empty() {
        return None;
    }
    let text: String = rules
        .iter()
        .map(|(gate, digest)| format!("{gate}={digest}\n"))
        .collect();
    Some(sha256(text.as_bytes())[..16].to_owned())
}

/// The [`print`] of this program's rules.
#[must_use]
pub fn this_print() -> String {
    print(&digests()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::*;

    fn root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
    }

    #[test]
    fn the_built_digests_are_those_of_the_listed_sources() {
        assert_eq!(BUILT.len(), RULE_SETS.len());
        for ((gate, files), (built_gate, built)) in RULE_SETS.iter().zip(BUILT) {
            assert_eq!(gate, built_gate);
            assert_eq!(rules_digest(&root(), files).unwrap(), *built, "{gate}");
        }
    }

    #[test]
    fn every_module_of_g1_is_among_its_rules() {
        let (_, files) = RULE_SETS.iter().find(|(g, _)| *g == "g1").unwrap();
        // The files `g1/mod.rs` declares under `#[cfg(test)]`.
        let tests = ["live_tests.rs", "properties.rs", "tests.rs"];
        let dir = root().join("crates/validate/src/gates/g1");
        for entry in std::fs::read_dir(&dir).unwrap() {
            let name = entry.unwrap().file_name().to_string_lossy().into_owned();
            if tests.contains(&name.as_str()) {
                continue;
            }
            let path = format!("crates/validate/src/gates/g1/{name}");
            assert!(files.contains(&path.as_str()), "{path} is not listed");
        }
    }

    #[test]
    fn a_digest_follows_the_contents_alone() {
        let one = tempfile::tempdir().unwrap();
        let two = tempfile::tempdir().unwrap();
        let files = ["a/x.rs", "b.rs"];
        for (dir, eol) in [(one.path(), "\n"), (two.path(), "\r\n")] {
            std::fs::create_dir_all(dir.join("a")).unwrap();
            std::fs::write(dir.join("a/x.rs"), format!("fn x() {{}}{eol}// tol{eol}")).unwrap();
            std::fs::write(dir.join("b.rs"), format!("const T: f64 = 1e-9;{eol}")).unwrap();
        }
        let digest = rules_digest(one.path(), &files).unwrap();
        assert_eq!(
            digest,
            "89b81f36e5a0b8a8f30feb13de78e7e940091559392adf5e15c1af5bcd8dbe9e"
        );
        // Another place, other line endings, another order: the same digest.
        assert_eq!(
            rules_digest(two.path(), &["b.rs", "a/x.rs"]).unwrap(),
            digest
        );
        // A changed tolerance: another.
        std::fs::write(two.path().join("b.rs"), "const T: f64 = 1e-6;\n").unwrap();
        assert_ne!(rules_digest(two.path(), &files).unwrap(), digest);
        // A file moved: another, though its bytes are the same.
        std::fs::create_dir_all(one.path().join("c")).unwrap();
        std::fs::rename(one.path().join("b.rs"), one.path().join("c/b.rs")).unwrap();
        assert_ne!(
            rules_digest(one.path(), &["a/x.rs", "c/b.rs"]).unwrap(),
            digest
        );
        // A listed file that is gone: an error, never a digest without it.
        assert!(rules_digest(one.path(), &files).is_err());
    }

    #[test]
    fn a_print_is_of_the_gates_and_their_digests() {
        let rules = |pairs: &[(&str, &str)]| -> BTreeMap<String, String> {
            pairs
                .iter()
                .map(|(g, d)| ((*g).to_owned(), (*d).to_owned()))
                .collect()
        };
        let both = print(&rules(&[("g1", "aa"), ("tooltips", "bb")])).unwrap();
        assert_eq!(both.len(), 16);
        assert_ne!(
            print(&rules(&[("g1", "ab"), ("tooltips", "bb")])).unwrap(),
            both
        );
        assert_ne!(print(&rules(&[("g1", "aa")])).unwrap(), both);
        assert_eq!(print(&BTreeMap::new()), None);
        assert_eq!(this_print().len(), 16);
    }
}
