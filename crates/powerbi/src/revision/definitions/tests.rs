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
    let returned = |theme: &[u8]| {
        DefinitionParts(BTreeMap::from([
            ("definition/report.json".into(), report.to_vec()),
            (THEME.into(), theme.to_vec()),
        ]))
    };
    let checked = returned(bytes)
        .match_parts(&opened, "Report", Some(b"{}"), &pin, "")
        .unwrap();
    assert_eq!(checked.exceptions, ["pinned base theme", "report binding"]);
    assert_eq!(checked.raw[THEME], bytes);
    let other = BTreeMap::from([("definition/report.json", bytes.as_slice())]);
    for (saved, rewrite, theme_pin, theme) in [
        (&opened, Some(b"{}".as_slice()), "", bytes.as_slice()),
        (&opened, None, pin.as_str(), bytes.as_slice()),
        (
            &opened,
            Some(b"{}".as_slice()),
            pin.as_str(),
            b"{ }".as_slice(),
        ),
        (
            &other,
            Some(b"{}".as_slice()),
            pin.as_str(),
            bytes.as_slice(),
        ),
    ] {
        assert_eq!(
            returned(theme)
                .match_parts(saved, "Report", rewrite, theme_pin, "")
                .err(),
            Some(Error::Addition)
        );
    }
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

type Opened<'a> = BTreeMap<&'a str, &'a [u8]>;
type Returned = BTreeMap<String, Vec<u8>>;

const STAND_IN_BINDING: &str = "semanticModelId=cccccccc-cccc-cccc-cccc-cccccccccccc";
const STAND_IN_THEME: &[u8] = b"{\"name\":\"Stand-in\"}";
const REPORT_REVISION: &str = "d05b67990eeddd1f0ac8d6df2a901a308b2362f754689d06dac31bab2c78acb0";
const MODEL_REVISION: &str = "f0da9aa47c575a0a15e21ef132df1349da84f3bdd994729005d8a697d9945da4";

fn opened(project: &crate::comparison::join::ComparisonProject) -> [Opened<'_>; 2] {
    let [report, model] = DefinitionEntry::REVENUE_OPPORTUNITIES.prefixes();
    let mut parts = [Opened::new(), Opened::new()];
    for (path, body) in project.definition_parts() {
        if let Some(path) = path.strip_prefix(report) {
            parts[0].insert(path, body);
        } else {
            parts[1].insert(path.strip_prefix(model).unwrap(), body);
        }
    }
    parts
}

fn wire(raw: &Returned) -> DefinitionParts {
    let encoded = raw
        .iter()
        .map(|(path, bytes)| (path, STANDARD.encode(bytes)))
        .collect::<Vec<_>>();
    DefinitionParts::decode(
        encoded
            .iter()
            .map(|(path, bytes)| (path.as_str(), "InlineBase64", bytes.as_str())),
    )
    .unwrap()
}

fn sample() -> Option<(
    crate::comparison::join::ComparisonProject,
    DefinitionEntry,
    [Returned; 2],
)> {
    use crate::{Entry, comparison::join::ComparisonProject};
    use std::{fmt::Write as _, fs};

    let root = rfm_testkit::samples::sample("power-bi", "ripbi")?;
    let source =
        ComparisonProject::open(&root, Entry::Shortcut("Revenue Opportunities.pbip")).unwrap();
    let recipe = &DefinitionEntry::REVENUE_OPPORTUNITIES;
    let [report, _] = recipe.prefixes();
    let mut replies = opened(&source).map(|parts| {
        parts
            .into_iter()
            .map(|(path, body)| (path.to_owned(), body.to_vec()))
            .collect::<Returned>()
    });
    let mut wrapper: Value = serde_json::from_slice(&replies[0]["definition.pbir"]).unwrap();
    wrapper["datasetReference"] = json!({"byConnection":{"connectionString":STAND_IN_BINDING}});
    replies[0].insert(
        "definition.pbir".into(),
        serde_json::to_vec(&wrapper).unwrap(),
    );
    let mut fixture_pins = String::new();
    let mut paths = BTreeSet::new();
    let mut theme_rows = 0;
    for row in recipe.report_pins.lines() {
        let (path, pin) = row.split_once('\t').unwrap();
        assert!(paths.insert(path), "duplicated table path");
        assert_eq!(pin.len(), 64);
        assert!(pin.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')));
        let (body, pin) = if path.contains("/BaseThemes/") {
            let report: Value =
                serde_json::from_slice(&replies[0]["definition/report.json"]).unwrap();
            let theme = &report["themeCollection"]["baseTheme"];
            let (package, name) = (
                theme["type"].as_str().unwrap(),
                theme["name"].as_str().unwrap(),
            );
            assert_eq!(
                path,
                format!("StaticResources/{package}/BaseThemes/{name}.json")
            );
            theme_rows += 1;
            (STAND_IN_THEME.to_vec(), hex(STAND_IN_THEME))
        } else {
            let body = fs::read(root.join(report).join(path)).unwrap();
            assert_eq!(hex(&body), pin, "{path}");
            (body, pin.to_owned())
        };
        assert!(replies[0].insert(path.into(), body).is_none());
        writeln!(fixture_pins, "{path}\t{pin}").unwrap();
    }
    assert_eq!((paths.len(), theme_rows), (12, 1));
    let entry = DefinitionEntry {
        report_pins: Box::leak(fixture_pins.into_boxed_str()),
        ..DefinitionEntry::REVENUE_OPPORTUNITIES
    };
    Some((source, entry, replies))
}

fn exact_report(
    entry: &DefinitionEntry,
    local: &Opened<'_>,
    reply: &Returned,
) -> Result<DefinitionEvidence, Error> {
    wire(reply).match_report(entry, local, |c| c == STAND_IN_BINDING)
}

#[test]
fn invented_entry_hands_its_theme_pin_to_the_matcher() {
    let mut opened = REPORT
        .iter()
        .map(|&path| (path, b"{}".as_slice()))
        .collect::<Opened<'_>>();
    opened.insert(
        "definition.pbir",
        br#"{"datasetReference":{"byPath":{"path":"../Invented.SemanticModel"}}}"#,
    );
    opened.insert(
        "definition/report.json",
        br#"{"themeCollection":{"baseTheme":{"name":"CY24SU02"}}}"#,
    );
    let mut reply = opened
        .iter()
        .map(|(&path, &body)| (path.to_owned(), body.to_vec()))
        .collect::<Returned>();
    let bound = json!({"datasetReference":{"byConnection":{"connectionString":STAND_IN_BINDING}}});
    reply.insert(
        "definition.pbir".into(),
        serde_json::to_vec(&bound).unwrap(),
    );
    reply.insert(THEME.into(), STAND_IN_THEME.to_vec());
    let entry = DefinitionEntry {
        theme_pin: Box::leak(hex(STAND_IN_THEME).into_boxed_str()),
        ..DefinitionEntry::INVENTED
    };
    assert!(exact_report(&entry, &opened, &reply).is_ok());
    assert_eq!(
        exact_report(&DefinitionEntry::INVENTED, &opened, &reply).err(),
        Some(Error::Addition)
    );
    assert_eq!(DefinitionEntry::INVENTED.theme_pin, THEME_DIGEST);
}

#[test]
fn strict_entry_matches_both_opened_labels_with_all_returned_pins() {
    let Some((source, entry, [mut report, mut model])) = sample() else {
        return;
    };
    let [saved, local] = opened(&source);
    assert!(entry.report_pins.lines().all(|row| {
        let (path, _) = row.split_once('\t').unwrap();
        !saved.contains_key(path) && !local.contains_key(path)
    }));
    for metadata in [false, true] {
        if metadata {
            report.insert(
                ".platform".into(),
                br#"{"metadata":{"type":"Report"}}"#.to_vec(),
            );
            model.insert(
                ".platform".into(),
                br#"{"metadata":{"type":"SemanticModel"}}"#.to_vec(),
            );
        }
        let r = exact_report(&entry, &saved, &report).unwrap();
        let m = wire(&model).match_model(&entry, &local).unwrap();
        assert_eq!(
            (r.digest.as_str(), m.digest.as_str()),
            (REPORT_REVISION, MODEL_REVISION)
        );
        assert!(m.declares_no_roles());
        assert_eq!(
            r.exceptions
                .iter()
                .filter(|&&kind| kind == "pinned returned part")
                .count(),
            12
        );
    }
    report.insert(
        ".platform".into(),
        br#"{"metadata":{"type":"SemanticModel"}}"#.to_vec(),
    );
    assert_eq!(
        exact_report(&entry, &saved, &report).err(),
        Some(Error::Addition)
    );
}

fn strict_red(case: &str, expected: Error) {
    let Some((source, entry, [mut report, mut model])) = sample() else {
        return;
    };
    let [saved, local] = opened(&source);
    let phone = |map: &Returned| {
        map.keys()
            .find(|p| p.ends_with("/mobile.json"))
            .unwrap()
            .clone()
    };
    let actual = match case {
        "model-layout" => {
            model.insert("diagramLayout.json".into(), b"{}".to_vec());
            wire(&model).match_model(&entry, &local)
        }
        _ => {
            match case {
                "opened" => {
                    let body = report.get_mut("definition/version.json").unwrap();
                    let index = body.windows(7).position(|w| w == b"\"2.0.0\"").unwrap();
                    body[index + 1] = b'9';
                }
                "phone" | "shape" | "theme" => {
                    let path = match case {
                        "phone" => phone(&report),
                        "shape" => report
                            .keys()
                            .find(|p| p.ends_with(".topo.json"))
                            .unwrap()
                            .clone(),
                        _ => report
                            .keys()
                            .find(|p| p.contains("/BaseThemes/"))
                            .unwrap()
                            .clone(),
                    };
                    report.get_mut(&path).unwrap().push(b' ');
                }
                "extra" => {
                    report.insert(
                        "definition/ordinary-extra.json".into(),
                        report[&phone(&report)].clone(),
                    );
                }
                "missing" => {
                    report.remove(&phone(&report)).unwrap();
                }
                _ => panic!("unknown red"),
            }
            exact_report(&entry, &saved, &report)
        }
    };
    let actual = actual.err();
    println!("{case}: {actual:?}");
    assert_eq!(actual, Some(expected), "{case}");
}

macro_rules! red {
    ($name:ident, $case:literal, $kind:ident) => {
        #[test]
        fn $name() {
            strict_red($case, Error::$kind);
        }
    };
}

red!(strict_red_opened, "opened", Changed);
red!(strict_red_phone, "phone", Changed);
red!(strict_red_shape, "shape", Changed);
red!(strict_red_theme, "theme", Changed);
red!(strict_red_extra, "extra", Addition);
red!(strict_red_missing, "missing", Changed);
red!(strict_red_model_layout, "model-layout", Addition);

#[test]
fn strict_entry_refuses_legacy_theme_and_keeps_model_authority() {
    let Some((source, entry, [mut report, mut model])) = sample() else {
        return;
    };
    let [saved, _] = opened(&source);
    assert_eq!(
        exact_report(&DefinitionEntry::INVENTED, &saved, &report).err(),
        Some(Error::Coverage)
    );
    let sample_phone = entry
        .report_pins
        .lines()
        .find(|row| row.contains("/mobile.json"))
        .unwrap()
        .split_once('\t')
        .unwrap()
        .0;
    let legacy_opened = BTreeMap::from([(
        "definition/report.json",
        br#"{"themeCollection":{"baseTheme":{"name":"CY24SU02"}}}"#.as_slice(),
    )]);
    let legacy_raw = DefinitionParts(BTreeMap::from([
        (
            "definition/report.json".to_owned(),
            legacy_opened["definition/report.json"].to_vec(),
        ),
        (sample_phone.to_owned(), report[sample_phone].clone()),
    ]));
    assert_eq!(
        legacy_raw
            .match_parts(
                &legacy_opened,
                "Report",
                Some(b"{}"),
                DefinitionEntry::INVENTED.theme_pin,
                DefinitionEntry::INVENTED.report_pins,
            )
            .err(),
        Some(Error::Addition)
    );
    report.insert(THEME.into(), STAND_IN_THEME.to_vec());
    assert_eq!(
        exact_report(&entry, &saved, &report).err(),
        Some(Error::Addition)
    );

    model
        .get_mut("definition/model.tmdl")
        .unwrap()
        .extend(b"\nrole SyntheticReader\n");
    let open = model
        .iter()
        .map(|(path, body)| (path.as_str(), body.as_slice()))
        .collect::<Opened<'_>>();
    assert!(
        !wire(&model)
            .match_model(&entry, &open)
            .unwrap()
            .declares_no_roles()
    );

    let table = model
        .keys()
        .find(|p| {
            p.starts_with("definition/tables/")
                && std::str::from_utf8(&model[*p])
                    .unwrap()
                    .contains("mode: import")
        })
        .unwrap()
        .clone();
    let nonimport = std::str::from_utf8(&model[&table]).unwrap().replacen(
        "mode: import",
        "mode: directQuery",
        1,
    );
    model.insert(table, nonimport.into_bytes());
    let open = model
        .iter()
        .map(|(path, body)| (path.as_str(), body.as_slice()))
        .collect::<Opened<'_>>();
    assert_eq!(
        wire(&model).match_model(&entry, &open).err(),
        Some(Error::Mode)
    );
}
