//! Test helpers shared by the crates of this workspace. Use as a dev-dependency only.
//!
//! - [`corpus`] finds the public sample workbooks fetched by `cargo xtask corpus fetch`, and
//!   decides whether a test skips or fails when one is missing.
//! - [`conformance`] writes the conformance workbook, which verifies the function table against
//!   Tableau once published and captured.
//! - [`maps`] writes the maps fixture (`corpus/maps`): a symbol and a filled map.
//! - [`samples`] finds the public samples of a source other than Tableau workbooks, fetched by
//!   `cargo xtask corpus fetch --source <source>`, and skips or fails as [`corpus`] does.
//! - [`TwbxBuilder`] and [`Fixture`] build synthetic workbooks in temporary directories, so tests
//!   never need third-party content checked into the repository.
//! - [`access`] builds synthetic Access template packages the same way.
//! - [`bounded`] checks charged output and visits Rust sources for bounded-reader tests.
//! - [`powerbi`] builds synthetic Power BI project folders.
//!
//! Helpers here panic with a descriptive message instead of returning errors, because a panic
//! is how a test reports failure.

#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "test support code: panicking is how a failed precondition is reported"
)]

pub mod access;
pub mod bounded;
pub mod conformance;
pub mod corpus;
mod fixture;
pub mod maps;
pub mod powerbi;
pub mod samples;

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

pub use fixture::{Fixture, SYNTHETIC_SOURCE_BUILD, SYNTHETIC_VERSION, TwbxBuilder, workbook_xml};

/// The root directory of the Cargo workspace (the directory whose `Cargo.toml` has a
/// `[workspace]` table).
///
/// Found by walking up from this crate's manifest directory, so it works from any test,
/// regardless of the current directory.
///
/// # Panics
///
/// Panics if no ancestor directory has a workspace manifest, which means the checkout is broken.
#[must_use]
pub fn workspace_root() -> &'static Path {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| {
        let start = Path::new(env!("CARGO_MANIFEST_DIR"));
        start
            .ancestors()
            .find(|dir| is_workspace_root(dir))
            .unwrap_or_else(|| {
                panic!(
                    "no Cargo.toml with a [workspace] table above {}",
                    start.display()
                )
            })
            .to_path_buf()
    })
}

fn is_workspace_root(dir: &Path) -> bool {
    std::fs::read_to_string(dir.join("Cargo.toml"))
        .ok()
        .and_then(|text| text.parse::<toml::Table>().ok())
        .is_some_and(|manifest| manifest.contains_key("workspace"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workspace_root_contains_the_corpus_manifest() {
        let root = workspace_root();
        assert!(root.join("Cargo.toml").is_file());
        assert!(root.join("corpus").join("manifest.toml").is_file());
    }
}
