//! `cargo xtask conformance`: write the conformance workbook's committed files
//! (`rfm_testkit::conformance`) and print what each worksheet verifies.

use std::fs;
use std::path::PathBuf;

use anyhow::Context as _;
use rfm_testkit::conformance::{self, Format};

/// Writes the generated files into `out` (default `corpus/conformance`), with LF line endings,
/// with each of `options` (`name` or `name=value`) changing one format guess. Changed guesses
/// need `out`: the committed files are the defaults'.
pub fn write(out: Option<PathBuf>, options: &[String]) -> anyhow::Result<()> {
    let mut format = Format::default();
    for option in options {
        format.apply(option)?;
    }
    if !format.changed().is_empty() && out.is_none() {
        anyhow::bail!(
            "--option changes a guess, which the committed files must not: give --out <dir>"
        );
    }
    let dir = out.unwrap_or_else(|| {
        rfm_testkit::workspace_root()
            .join("corpus")
            .join("conformance")
    });
    fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
    for (name, value) in format.changed() {
        println!("option {name} = {value}");
    }
    for (name, contents) in conformance::files_with(&format) {
        let path = dir.join(name);
        fs::write(&path, contents).with_context(|| format!("writing {}", path.display()))?;
        println!("wrote {}", path.display());
    }
    Ok(())
}

/// Prints the coverage table: each worksheet, the function-table rows and the assumptions it
/// verifies once captured.
pub fn coverage() {
    print!("{}", conformance::coverage_markdown());
}

/// Prints the format guesses as a markdown table.
pub fn options() {
    print!("{}", conformance::options_markdown());
}
