use super::*;

#[test]
fn wire_parts_are_strict_before_any_exception() {
    #[rustfmt::skip]
    let bad = [
        ("../part.json", "e30=", Error::Path), ("definition\\report.json", "e30=", Error::Path), ("CON.json", "e30=", Error::Path),
        ("part.json", "e31=", Error::Content), ("part.json", "e30", Error::Content), ("part.json", "e 30", Error::Content),
        ("part.json", "_w==", Error::Content), ("part.json", "/w==", Error::Content), ("part.json", "ew==", Error::Content),
        (".platform", "eyJhIjoxLCJhIjoyfQ==", Error::Content),
    ];
    let part = |path, payload| (path, "InlineBase64", payload);
    for (path, payload, error) in bad {
        assert_eq!(
            DefinitionParts::decode([part(path, payload)]).err(),
            Some(error),
            "{path} {payload}"
        );
    }
    for second in ["part.json", "PART.json", "part.json."] {
        assert!(matches!(
            DefinitionParts::decode([part("part.json", "e30="), part(second, "e30=")]),
            Err(Error::Path)
        ));
    }
    let long = format!(
        "{}.json",
        "x".repeat(Limits::default().max_path_bytes as usize)
    );
    assert_eq!(
        DefinitionParts::decode([part(&long, "e30=")]).err(),
        Some(Error::Path)
    );
    let many: Vec<_> = (0..=Limits::default().max_parts)
        .map(|i| format!("p{i}.json"))
        .collect();
    assert_eq!(
        DefinitionParts::decode(many.iter().map(|p| part(p, "e30="))).err(),
        Some(Error::Content)
    );
}

#[test]
fn theme_exception_needs_declared_name_and_pin_of_exact_raw_bytes() {
    let bytes = b"{}";
    let pin = hex(bytes);
    let report = br#"{"themeCollection":{"baseTheme":{"name":"CY24SU02"}}}"#;
    let opened = BTreeMap::from([("definition/report.json", report.as_slice())]);
    assert!(theme_is_pinned(&opened, bytes, &pin).unwrap());
    let returned = DefinitionParts(BTreeMap::from([
        ("definition/report.json".into(), report.to_vec()),
        (THEME.into(), bytes.to_vec()),
    ]));
    let checked = returned
        .match_parts(&opened, "Report", Some(b"{}"), &pin)
        .unwrap();
    assert_eq!(checked.exceptions, ["pinned base theme", "report binding"]);
    assert_eq!(checked.raw[THEME], bytes);
    assert!(!theme_is_pinned(&opened, b"{ }", &pin).unwrap());
    let other = BTreeMap::from([("definition/report.json", bytes.as_slice())]);
    assert!(!theme_is_pinned(&other, bytes, &pin).unwrap());
}

#[test]
fn model_authority_requires_readable_import_partitions_and_no_roles() {
    use crate::model::attested::{import_only, no_roles};
    for model in ["model Toy\n", "model Toy\n\tdefaultMode: directQuery\n"] {
        let parts = BTreeMap::from([
            ("definition/model.tmdl".into(), model.as_bytes().to_vec()),
            (
                "definition/tables/Toy.tmdl".into(),
                b"table Toy\n\tpartition Toy = m\n".to_vec(),
            ),
        ]);
        assert!(import_only(&parts).is_none());
    }
    for (modes, accepted) in [
        ("", true),
        ("\t\tmode: default\n", true),
        ("\t\tmode: import\n", true),
        ("\t\tmode: unknown\n", false),
        ("\t\tmode: directQuery\n", false),
        ("\tpartition Other = m\n\t\tmode: directQuery\n", false),
    ] {
        let table = format!("table Toy\n\tpartition Toy = m\n{modes}");
        let mut parts = BTreeMap::from([
            (
                "definition/model.tmdl".into(),
                b"model Toy\n\tdefaultMode: import\n".to_vec(),
            ),
            ("definition/tables/Toy.tmdl".into(), table.into_bytes()),
        ]);
        assert_eq!(import_only(&parts).is_some(), accepted, "{modes}");
        if accepted {
            assert!(no_roles(&parts));
            parts.insert(
                "definition/roles/Reader.tmdl".into(),
                b"role Reader\n".to_vec(),
            );
            assert!(!no_roles(&parts));
        }
    }
}
