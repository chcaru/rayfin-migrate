use rfm_powerbi::revision::Revision;

#[path = "revision/definitions.rs"]
mod definitions;

use super::{fixture, input, run_fixture};
use crate::power_bi::report::{Offline, ReportCapture};

#[test]
fn committed_parts_feed_revisions_at_the_offline_mapper_seam() {
    let path = fixture().join("invented_comparison.pbip");
    let out = tempfile::tempdir().unwrap();
    run_fixture(
        input(&path, &out.path().join("card"), ReportCapture::Missing),
        || {},
        |opened, evidence| {
            assert!(opened.definition_parts().all(|(path, _)| {
                path.starts_with("Invented.Report/") || path.starts_with("Invented.SemanticModel/")
            }));
            for (prefix, count, digest) in [
                (
                    "Invented.Report/",
                    9,
                    "672b8465dd7a9fa8ac1b2024b60d7f5e4c0331fd440303ee6743e94771cd1e4d",
                ),
                (
                    "Invented.SemanticModel/",
                    4,
                    "287190cc90017231babb605bd65c34d462734dea909d29fdcbaa565a66d4c52b",
                ),
            ] {
                let parts: Vec<_> = opened
                    .definition_parts()
                    .filter_map(|(path, bytes)| path.strip_prefix(prefix).map(|name| (name, bytes)))
                    .collect();
                assert_eq!(parts.len(), count, "{prefix}");
                for (path, _) in &parts {
                    println!("opened part: {prefix}{path}");
                }
                assert_eq!(
                    Revision::from_parts(parts).unwrap().digest().unwrap(),
                    digest,
                    "{prefix}"
                );
            }
            opened.compare_offline(evidence, &mut Offline)
        },
    );
}
