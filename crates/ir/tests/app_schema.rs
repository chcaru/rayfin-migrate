//! The assembly input is a contract with the TypeScript assembler.
//! Any change to the generated schema text, descriptions included, needs a new version and a new
//! row. Rows are append-only: once landed, a changed row is a review failure. Shape changes the
//! schema does not express (what a producer writes) still need a bump by hand.
//! Read a page's kind and size through `page_spec`, never from `plan`.

use rfm_ir::app::{APP_INPUT_VERSION, AppInput};
use rfm_ir::json_schema;
use sha2::{Digest, Sha256};

const SCHEMA_VERSIONS: &[(u32, &str)] = &[
    (
        15,
        "8087600efd4e6a124edf9511fd3d02009237057473afde2ff18c48f4d3a9dcbb",
    ),
    (
        16,
        "99a2663ee9835c87235e4481fdaa46557b5dd42bdf03ef0b9101fa8988c94793",
    ),
    (
        17,
        "e67dfa46dd7693479c707427545321f8069c75202e161c6d13204410284ec8a9",
    ),
    (
        18,
        "406b107ed2c53e8b05e3d647a1239cc17de9f25152046ef0d87297276e415237",
    ),
    (
        19,
        "ae9ed3235301f9fe27e916bdcefb636c441d8405c622e6c97335c170ffa25a34",
    ),
    (
        20,
        "595a074634d216b68a68501c8ea364d0058f059c95db1f6525ef5f511d1a2bf3",
    ),
    (
        21,
        "ac37af43ac1d6051efb461ed0ee78afe1319b136c852432433fae17d604a6447",
    ),
    (
        22,
        "d655d56fb3d0eb81ee1b5294b5a2169cf72d9f97e205d641fc9590f175f35326",
    ),
    (
        23,
        "e06662bd3214623a35b2f2510abb62b67b0aaa083270aad38509e50fcb42f3b2",
    ),
];

#[test]
fn app_input_schema_is_stable() {
    insta::assert_json_snapshot!("app_input", json_schema::<AppInput>());
}

#[test]
fn dashboard_schema_documents_the_two_non_nullable_page_shapes() {
    let schema = json_schema::<AppInput>();
    let properties = &schema["$defs"]["DashboardModule"]["properties"];
    assert_eq!(properties["page"]["$ref"], "#/$defs/PageSpec");
    let rule = "Exactly one of `plan` and `page` is present; \
                read the page's kind and size through `page_spec`";
    for field in ["plan", "page"] {
        assert!(
            properties[field]["description"]
                .as_str()
                .is_some_and(|text| text.lines().collect::<Vec<_>>().join(" ").contains(rule)),
            "the schema of {field} must describe the page-shape rule"
        );
    }
}

#[test]
fn the_typescript_assembler_uses_the_same_app_input_version() {
    let source = include_str!("../../../packages/assembler/src/input.ts");
    let export = format!("export const APP_INPUT_VERSION = {APP_INPUT_VERSION};");
    assert!(
        source.lines().any(|line| line == export),
        "the TypeScript assembler must declare `{export}`"
    );
}

#[test]
fn the_app_input_version_is_bumped_when_the_schema_changes() {
    assert!(SCHEMA_VERSIONS.windows(2).all(|pair| pair[0].0 < pair[1].0));
    let &(version, recorded) = SCHEMA_VERSIONS
        .last()
        .expect("record the app input schema version");
    assert_eq!(
        version, APP_INPUT_VERSION,
        "append a row for APP_INPUT_VERSION {APP_INPUT_VERSION} to SCHEMA_VERSIONS"
    );

    let schema = serde_json::to_string_pretty(&json_schema::<AppInput>())
        .expect("serialize the app input schema as snapshot JSON");
    let digest: String = Sha256::digest(schema.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    assert_eq!(
        digest,
        recorded,
        "the app input schema changed: bump APP_INPUT_VERSION to {} in Rust and TypeScript and \
         append ({}, \"{digest}\") to SCHEMA_VERSIONS",
        APP_INPUT_VERSION + 1,
        APP_INPUT_VERSION + 1,
    );
}
