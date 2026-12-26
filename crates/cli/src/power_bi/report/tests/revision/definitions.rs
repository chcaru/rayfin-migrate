use std::collections::BTreeMap;

use rfm_fabric::{attestation::Target, encoding::base64_encode};
use rfm_powerbi::revision::{DefinitionEntry, DefinitionParts, Error as MatchError};

use super::*;

type Parts<'a> = BTreeMap<&'a str, &'a [u8]>;

const W: &str = "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa";
const R: &str = "bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb";
const M: &str = "cccccccc-cccc-cccc-cccc-cccccccccccc";
const WORKSPACE: &str = "Workspace Toy";
const THEME: &str = "StaticResources/SharedResources/BaseThemes/CY24SU02.json";

fn decode(parts: &Parts<'_>) -> Result<DefinitionParts, MatchError> {
    let wire: Vec<_> = parts
        .iter()
        .rev()
        .map(|(&path, bytes)| (path, base64_encode(bytes)))
        .collect();
    DefinitionParts::decode(
        wire.iter()
            .map(|(path, payload)| (*path, "InlineBase64", payload.as_str())),
    )
}

#[test]
fn published_definition_parts_match_only_the_complete_opened_twin() {
    let out = tempfile::tempdir().unwrap();
    run_fixture(
        input(
            &fixture().join("invented_comparison.pbip"),
            &out.path().join("card"),
            ReportCapture::Missing,
        ),
        || {},
        |opened, evidence| {
            let entry = &DefinitionEntry::INVENTED;
            let (mut saved, mut model) = (Parts::new(), Parts::new());
            for (path, bytes) in opened.definition_parts() {
                if let Some(name) = path.strip_prefix("Invented.Report/") {
                    saved.insert(name, bytes);
                } else {
                    model.insert(path.strip_prefix("Invented.SemanticModel/").unwrap(), bytes);
                }
            }
            let target = Target::parse(W, R, M).unwrap();
            let mut wrapper: serde_json::Value =
                serde_json::from_slice(saved["definition.pbir"]).unwrap();
            wrapper["datasetReference"] = serde_json::json!({"byConnection":{"connectionString":format!("semanticModelId={M}")}});
            let live_wrapper = serde_json::to_vec_pretty(&wrapper).unwrap();
            let mut report = saved.clone();
            report.insert("definition.pbir", &live_wrapper);
            report.insert(".platform", br#"{"metadata":{"type":"Report"}}"#);
            let compare = |parts: &Parts<'_>| {
                decode(parts)?.match_report(entry, &saved, |c| {
                    target.matches_connection(c, WORKSPACE, "Toy")
                })
            };
            let matched = compare(&report).unwrap();
            assert_eq!(
                matched.digest,
                "672b8465dd7a9fa8ac1b2024b60d7f5e4c0331fd440303ee6743e94771cd1e4d"
            );
            assert_eq!(matched.raw["definition.pbir"], live_wrapper);
            assert_eq!(matched.raw[".platform"], report[".platform"]);
            assert_eq!(matched.exceptions, ["platform metadata", "report binding"]);
            let connection = format!(
                "Data Source=powerbi://api.powerbi.com/v1.0/myorg/{WORKSPACE};initial catalog=Toy;integrated security=ClaimsToken;semanticmodelid={M}"
            );
            let expanded = serde_json::json!({"byConnection":{"connectionString":connection}});
            #[rustfmt::skip]
            let references = [
                (expanded.clone(), None), (serde_json::json!({"byPath":{"path":"../Invented.SemanticModel"}}), Some(MatchError::Binding)),
                (serde_json::json!({"byConnection":{"connectionString":connection},"extra":true}), Some(MatchError::Binding)),
                (serde_json::json!({"$serde_json::private::RawValue":expanded.to_string()}), Some(MatchError::Content)),
            ].into_iter().chain([
                connection.replace(M, R), connection.replace(M, "bad"),
                connection.replace(WORKSPACE, W), connection.replace(WORKSPACE, "workspace toy"),
                connection.replace("catalog=Toy", "catalog=Other"), format!("{connection};semanticmodelid={M}"),
                format!("{connection};access mode=readonly"),
                connection.replace(&format!(";semanticmodelid={M}"), ""),
                connection.replace("ClaimsToken", "Other"),
                connection.replace("api.powerbi.com", "example.invalid"),
            ].map(|c| (serde_json::json!({"byConnection":{"connectionString":c}}), Some(MatchError::Binding))));
            for (index, (reference, expected)) in references.enumerate() {
                wrapper["datasetReference"] = reference;
                let bytes = serde_json::to_vec(&wrapper).unwrap();
                let mut candidate = report.clone();
                candidate.insert("definition.pbir", &bytes);
                assert_eq!(compare(&candidate).err(), expected, "binding case {index}");
            }
            let mut other_opened = saved.clone();
            other_opened.insert(
                "definition.pbir",
                br#"{"datasetReference":{"byPath":{"path":"../Other"}}}"#,
            );
            assert_eq!(
                decode(&report)
                    .unwrap()
                    .match_report(entry, &other_opened, |_| true)
                    .err(),
                Some(MatchError::Binding)
            );
            report.insert(THEME, b"{}");
            assert_eq!(compare(&report).err(), Some(MatchError::Addition));
            report.remove(THEME);
            report.insert(".platform", br#"{"metadata":{"type":"SemanticModel"}}"#);
            assert_eq!(compare(&report).err(), Some(MatchError::Addition));
            report.remove(".platform");
            report.insert("definition/version.json", br#"{"version":"9.0.0"}"#);
            assert_eq!(compare(&report).err(), Some(MatchError::Changed));
            report.remove("definition/version.json");
            assert_eq!(compare(&report).err(), Some(MatchError::Changed));
            let mut partial = saved.clone();
            partial.remove("definition/version.json");
            assert_eq!(
                decode(&report)
                    .unwrap()
                    .match_report(entry, &partial, |_| true)
                    .err(),
                Some(MatchError::Coverage)
            );
            let table = "definition/tables/Invented.tmdl";
            let crlf = str::from_utf8(model[table]).unwrap().replace('\n', "\r\n");
            let mut returned = model.clone();
            returned.insert(table, crlf.as_bytes());
            returned.insert(".platform", br#"{"metadata":{"type":"SemanticModel"}}"#);
            let matched = decode(&returned)
                .unwrap()
                .match_model(entry, &model)
                .unwrap();
            assert_eq!(matched.kind(), "SemanticModel");
            assert_eq!(matched.exceptions, ["platform metadata"]);
            returned.insert(THEME, b"{}");
            assert_eq!(
                decode(&returned).unwrap().match_model(entry, &model).err(),
                Some(MatchError::Addition)
            );
            returned.remove(THEME);
            let direct = crlf.replace("mode: import", "mode: directQuery");
            returned.insert(table, direct.as_bytes());
            assert_eq!(
                decode(&returned).unwrap().match_model(entry, &model).err(),
                Some(MatchError::Changed)
            );
            model.insert(table, direct.as_bytes());
            assert_eq!(
                decode(&returned).unwrap().match_model(entry, &model).err(),
                Some(MatchError::Mode)
            );
            model.remove(table);
            assert_eq!(
                decode(&returned).unwrap().match_model(entry, &model).err(),
                Some(MatchError::Coverage)
            );
            assert_eq!(
                matched.digest,
                "287190cc90017231babb605bd65c34d462734dea909d29fdcbaa565a66d4c52b"
            );
            assert_eq!(matched.raw[table], crlf.as_bytes());
            opened.compare_offline(evidence, &mut Offline)
        },
    );
}
