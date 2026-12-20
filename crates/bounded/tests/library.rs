//! Dependency version and ZIP layout audits.

#![allow(
    clippy::disallowed_types,
    reason = "the audit tests use standard collections"
)]

use std::io::{BufRead, BufReader};
use std::path::PathBuf;

#[test]
fn dependency_versions_match_the_bounds_audit() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("Cargo.lock");
    let lock = BufReader::new(std::fs::File::open(path).unwrap());
    let mut dependency = None;
    let mut locked = Vec::new();
    for line in lock.lines() {
        let line = line.unwrap();
        match line.as_str() {
            "[[package]]" => dependency = None,
            "name = \"hashbrown\"" => dependency = Some("hashbrown"),
            "name = \"indexmap\"" => dependency = Some("indexmap"),
            "name = \"roxmltree\"" => dependency = Some("roxmltree"),
            "name = \"zip\"" => dependency = Some("zip"),
            _ => {
                if let Some(version) = line
                    .strip_prefix("version = \"")
                    .and_then(|value| value.strip_suffix('"'))
                    && let Some(name) = dependency.take()
                {
                    locked.push((name, version.to_owned()));
                }
            }
        }
    }
    locked.sort_unstable();
    let versions: Vec<_> = locked
        .iter()
        .map(|(name, version)| (*name, version.as_str()))
        .collect();
    assert_eq!(
        versions,
        [
            ("hashbrown", "0.17.2"),
            ("indexmap", "2.14.2"),
            ("roxmltree", "0.21.2"),
            ("zip", "9.9.0"),
        ],
        "See Inventory bounds in docs/sources/access.md. Re-review the audit tables and ZIP \
         directory retention bound against the new dependency source."
    );
}

#[test]
fn zip_metadata_layout_matches_the_directory_retention_bound() {
    use std::mem::{align_of, size_of};
    use zip::read::{ZipArchiveMetadata, ZipFileEntry};
    use zip::{ExtraField, HasZipMetadata};

    fn entry_sizes<A, T, F>(
        _: for<'a> fn(&'a A) -> &'a T,
        _: for<'a> fn(&'a T) -> &'a F,
    ) -> (usize, usize, usize, usize) {
        (
            size_of::<T>(),
            align_of::<T>(),
            size_of::<(usize, Box<[u8]>, T)>(),
            size_of::<F>(),
        )
    }

    let (record, alignment, map_entry, fields) = entry_sizes(
        <ZipFileEntry<'_> as HasZipMetadata>::get_metadata,
        |entry| &entry.extra_fields,
    );
    let actual = [
        record,
        alignment,
        map_entry,
        size_of::<ExtraField>(),
        fields,
        size_of::<ZipArchiveMetadata>(),
        size_of::<Box<[u8]>>(),
        size_of::<usize>(),
    ];
    let audited = [136, 8, 160, 48, 16, 160, 16, 8];
    if cfg!(target_pointer_width = "64") {
        assert_eq!(actual, audited);
    } else {
        assert!(
            actual
                .into_iter()
                .zip(audited)
                .all(|(size, bound)| size <= bound)
        );
    }
}
