use rfm_testkit::powerbi::{
    PAGES, STATIC, card, cli_page, literal_visuals, page, put_page, put_visual, schema,
};

use super::*;

const REPORT: &str = "Invented.Report/definition/report.json";
const PAGE_DIR: &str = "Invented.Report/definition/pages/e2000000000000000000";
pub(super) const VISUALS: &str = "Invented.Report/definition/pages/e2000000000000000000/visuals";
const THEME: &str = "Invented.Report/StaticResources/RegisteredResources/Invented.pbip";
const MODEL: &str = "Invented.SemanticModel/definition/tables/Invented.tmdl";

fn copy(source: &Path, dest: &Path) {
    fs::create_dir_all(dest).unwrap();
    for item in fs::read_dir(source).unwrap() {
        let item = item.unwrap();
        let here = dest.join(item.file_name());
        if item.file_type().unwrap().is_dir() {
            copy(&item.path(), &here);
        } else {
            fs::copy(item.path(), here).unwrap();
        }
    }
}

pub(super) fn copy_fixture() -> tempfile::TempDir {
    let dest = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
    copy(&fixture(), dest.path());
    dest
}

pub(super) fn sort_bar_by_bucket(root: &Path) {
    let path = root.join(VISUALS).join(BAR).join("visual.json");
    let mut saved: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    saved["visual"]["query"]["sortDefinition"] = json!({
        "sort":[{"field":{"Column":{"Expression":{"SourceRef":{"Entity":"Invented"}},"Property":"Bucket"}},"direction":"Ascending"}],
        "isDefaultSort":false
    });
    fs::write(&path, serde_json::to_vec(&saved).unwrap()).unwrap();
}

#[test]
fn card_digest_uses_the_exact_selected_files_on_disk() {
    let tree = copy_fixture();
    let root = tree.path();
    let report_path = root.join(REPORT);
    let mut definition: Value = serde_json::from_slice(&fs::read(&report_path).unwrap()).unwrap();
    definition["themeCollection"]["customTheme"] = json!({
        "name":"Invented.pbip", "type":"RegisteredResources",
        "reportVersionAtImport":{"visual":"2.13.0","page":"2.1.0","report":"3.3.0"}
    });
    definition["resourcePackages"]
        .as_array_mut()
        .unwrap()
        .push(json!({
            "name":"RegisteredResources", "type":"RegisteredResources",
            "items":[{"name":"Invented.pbip","type":"CustomTheme","path":"Invented.pbip"},
                     {"name":"Raster","type":"Image","path":"pixel.png"}]
        }));
    fs::write(report_path, serde_json::to_vec(&definition).unwrap()).unwrap();
    let theme = root.join(THEME);
    fs::create_dir_all(theme.parent().unwrap()).unwrap();
    fs::write(&theme, br##"{"name":"Invented","dataColors":["#010203"]}"##).unwrap();
    let artwork = literal_visuals();
    let image = "Invented.Report/StaticResources/RegisteredResources/pixel.png";
    let image_visual = format!("{VISUALS}/artwork/visual.json");
    fs::copy(
        artwork.root().join(format!("{STATIC}/pixel.png")),
        root.join(image),
    )
    .unwrap();
    fs::create_dir(root.join(&image_visual).parent().unwrap()).unwrap();
    fs::copy(
        artwork
            .root()
            .join(format!("{PAGES}/first/visuals/artwork/visual.json")),
        root.join(&image_visual),
    )
    .unwrap();
    let crlf = fs::read_to_string(root.join(MODEL))
        .unwrap()
        .replace('\n', "\r\n");
    fs::write(root.join(MODEL), &crlf).unwrap();
    let relationships = "Invented.SemanticModel/definition/relationships.tmdl";
    fs::write(
        root.join(relationships),
        b"relationship InventedLink\n\tfromColumn: Invented.Bucket\n\ttoColumn: Invented.RowKey\n",
    )
    .unwrap();
    let extension = "Invented.Report/definition/reportExtensions.json";
    fs::write(root.join(extension), json!({"$schema":schema("reportExtension", "1.0.0"),"name":"Local",
        "entities":[{"name":"Invented","measures":[{"name":"Constant","dataType":"Double","expression":"1"}]}]
    }).to_string()).unwrap();
    let bookmark = "Invented.Report/definition/bookmarks/local.bookmark.json";
    fs::create_dir(root.join(bookmark).parent().unwrap()).unwrap();
    fs::write(root.join(bookmark), json!({"$schema":schema("bookmark","2.1.0"),"name":"local",
        "displayName":"Local","explorationState":{"version":"1.3","activeSection":PAGE,"sections":{}}}
    ).to_string()).unwrap();
    let ignored = [
        "Invented.Report/.platform",
        "Invented.SemanticModel/.pbi/localSettings.json",
    ];
    fs::create_dir_all(root.join(ignored[1]).parent().unwrap()).unwrap();
    for path in ignored {
        fs::write(root.join(path), b"{}").unwrap();
    }

    let mut names = [
        "Invented.Report/definition.pbir",
        REPORT,
        "Invented.Report/definition/version.json",
        "Invented.Report/definition/pages/pages.json",
        "Invented.SemanticModel/definition.pbism",
        "Invented.SemanticModel/definition/database.tmdl",
        "Invented.SemanticModel/definition/model.tmdl",
        MODEL,
        THEME,
        relationships,
        extension,
        bookmark,
        image,
        &image_visual,
    ]
    .map(str::to_owned)
    .to_vec();
    names.push(format!("{PAGE_DIR}/page.json"));
    names.extend((1..=4).map(|i| format!("{VISUALS}/e200000000000000000{i}/visual.json")));
    names.sort();
    let selected = ComparisonProject::open(root, Entry::Project).unwrap();
    assert_eq!(
        selected
            .definition_parts()
            .map(|(p, _)| p)
            .collect::<Vec<_>>(),
        names
    );
    let read = |p: &str| fs::read(root.join(p)).unwrap();
    assert_eq!(read(MODEL), crlf.as_bytes());
    assert!(crlf.contains("\r\n"));
    let bytes: Vec<_> = names.iter().map(|p| read(p)).collect();
    let disk_parts: Vec<_> = names
        .iter()
        .map(String::as_str)
        .zip(bytes.iter().map(Vec::as_slice))
        .collect();
    assert_eq!(selected.definition_parts().collect::<Vec<_>>(), disk_parts);
    let digest = report_source_digest(&disk_parts).unwrap();
    let mut reversed = disk_parts.clone();
    reversed.reverse();
    assert_eq!(report_source_digest(&reversed).unwrap(), digest);
    for i in 0..disk_parts.len() {
        let mut changed = disk_parts.clone();
        let mut bytes = disk_parts[i].1.to_vec();
        bytes.push(b'\n');
        changed[i].1 = &bytes;
        assert_ne!(
            report_source_digest(&changed).unwrap(),
            digest,
            "{}",
            names[i]
        );
    }
    assert!(report_source_digest(&[("../definition.pbir", b"no")]).is_err());

    let card_digest = || {
        let out = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
        let card = run_fixture(
            input(root, out.path(), ReportCapture::Missing),
            || {},
            |p, e| p.compare_offline(e, &mut Offline),
        );
        let ScorecardSource::Report { report } = card.source else {
            panic!("report card")
        };
        report.source_digest
    };
    assert_eq!(card_digest(), digest);
    for path in ignored {
        fs::write(root.join(path), b"{\"changed\":true}").unwrap();
    }
    assert_eq!(card_digest(), digest);
    let mut new_bytes = fs::read(&theme).unwrap();
    new_bytes.push(b'\n');
    fs::write(&theme, &new_bytes).unwrap();
    let mut changed = disk_parts;
    changed.iter_mut().find(|p| p.0 == THEME).unwrap().1 = &new_bytes;
    let next = card_digest();
    assert_ne!(next, digest);
    assert_eq!(next, report_source_digest(&changed).unwrap());
}

#[test]
fn available_capture_cannot_fill_absent_page_or_visual() {
    let tree = copy_fixture();
    let second = tree.path().join("Invented.Report/definition/pages/second");
    fs::create_dir(&second).unwrap();
    fs::write(
        second.join("page.json"),
        serde_json::to_vec(&page("second", "Absent")).unwrap(),
    )
    .unwrap();
    let mut doc: Value = serde_json::from_slice(CAPTURE).unwrap();
    let page = &mut doc["pages"][0];
    page["visuals"].as_array_mut().unwrap().remove(1);
    page["sdkVisualCount"] = json!(3);
    let record = tree.path().join("capture.json");
    let bytes = serde_json::to_vec(&doc).unwrap();
    Capture::parse(&bytes).unwrap();
    fs::write(&record, bytes).unwrap();
    let out = tree.path().join("card");
    let card = run_fixture(
        input(tree.path(), &out, ReportCapture::File(&record)),
        || {},
        |p, e| p.compare(e, settings(), &mut Typed(vec![], false)),
    );
    let ScorecardSource::Report { report } = card.source else {
        panic!("report card")
    };
    assert_eq!(report.evidence_status, ReportEvidenceStatus::Available);
    assert_eq!(
        report
            .pages
            .iter()
            .map(|p| (
                p.input.id.as_str(),
                p.input.coverage,
                p.input.missing_reason
            ))
            .collect::<Vec<_>>(),
        [
            (PAGE, ReportCoverage::Present, None),
            (
                "second",
                ReportCoverage::Missing,
                Some(ReportMissingReason::NoRecord)
            )
        ]
    );
    assert_eq!(
        report
            .visuals
            .iter()
            .map(|v| (v.id.as_str(), v.reasons.as_slice()))
            .collect::<Vec<_>>(),
        [
            (
                "e2000000000000000000/e2000000000000000001",
                &[Reason::QueryNotRun][..]
            ),
            (
                "e2000000000000000000/e2000000000000000002",
                &[Reason::NoRecord][..]
            ),
            ("e2000000000000000000/e2000000000000000003", &[][..]),
            (
                "e2000000000000000000/e2000000000000000004",
                &[Reason::Refused][..]
            ),
        ]
    );
}

#[test]
fn invalid_scope_names_refuse_without_a_finished_card() {
    for bad in [
        "valid",
        "duplicate page",
        "duplicate visual",
        "slash page",
        "slash visual",
        "empty page",
        "empty visual",
        "missing page",
        "missing visual",
        "unreadable page",
        "unreadable visual",
        "hidden missing kind",
        "hidden double kind",
    ] {
        let tree = cli_page();
        let mut saved = page("first", "First");
        let mut visual = card();
        let is_page = bad.ends_with("page");
        let decl = if is_page { &mut saved } else { &mut visual };
        match bad.split_whitespace().next().unwrap() {
            "empty" => decl["name"] = json!(""),
            "slash" => decl["name"] = json!("bad/name"),
            "missing" => {
                decl.as_object_mut().unwrap().remove("name");
            }
            "hidden" => {
                decl["isHidden"] = json!(true);
                if bad == "hidden missing kind" {
                    decl["visual"].as_object_mut().unwrap().remove("visualType");
                } else {
                    decl["visualGroup"] = json!({});
                }
            }
            _ => {}
        }
        put_page(&tree, "one", &saved);
        put_visual(&tree, "one", "first-folder", &visual);
        let path = match bad {
            "duplicate page" => {
                put_page(&tree, "two", &saved);
                format!("{PAGES}/one/page.json")
            }
            "duplicate visual" => {
                put_visual(&tree, "one", "second-folder", &visual);
                format!("{PAGES}/one/visuals/second-folder/visual.json")
            }
            _ if is_page => format!("{PAGES}/one/page.json"),
            _ => format!("{PAGES}/one/visuals/first-folder/visual.json"),
        };
        if bad.starts_with("unreadable") {
            fs::write(tree.root().join(&path), b"{").unwrap();
        }
        let out = tree.root().join("card");
        let result = run_report(input(tree.root(), &out, ReportCapture::Missing), |i, b| {
            compare(i, b, |p, e| p.compare_offline(e, &mut Offline))
        });
        if bad == "valid" {
            result.unwrap();
            assert!(out.join("scorecard.json").is_file() && out.join("scorecard.html").is_file());
            continue;
        }
        let Err(error) = result else {
            panic!("{bad} must be an input error")
        };
        let error = error.to_string();
        assert!(
            error.contains("the report card cannot represent"),
            "{bad}: {error}"
        );
        assert!(error.contains(&path), "{bad}: {error}");
        assert!(
            !error.contains(&tree.root().display().to_string()),
            "{error}"
        );
        assert!(!out.join("scorecard.json").exists(), "{bad}");
        assert!(!out.join("scorecard.html").exists(), "{bad}");
    }
}

#[test]
fn supplied_open_error_prevents_card() {
    let out = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
    let err = join::OpenError::ProjectChanged;
    let message = err.to_string();
    let result = run_report(
        input(&fixture(), out.path(), ReportCapture::Missing),
        |_, bytes| {
            compare_opened(Err(err.into()), bytes, |_, _| {
                panic!("must not judge a changed project")
            })
        },
    );
    assert!(matches!(result, Err(Error::Step(detail)) if detail == message));
    assert!(!out.path().join("scorecard.json").exists());
    assert!(!out.path().join("scorecard.html").exists());
}

#[test]
fn report_rules_track_source_changes() {
    assert_eq!(
        RULES.iter().map(|(path, _)| *path).collect::<Vec<_>>(),
        [
            "crates/cli/src/power_bi/report.rs",
            "crates/powerbi/src/project.rs",
            "crates/powerbi/src/read.rs",
            "crates/powerbi/src/visual.rs",
            "crates/powerbi/src/produce.rs",
            "crates/powerbi/src/produce/binding.rs",
            "crates/powerbi/src/comparison/capture.rs",
            "crates/powerbi/src/comparison/capture/check.rs",
            "crates/powerbi/src/comparison/capture/wire.rs",
            "crates/powerbi/src/comparison/join.rs",
            "crates/powerbi/src/comparison/join/scope.rs",
            "crates/powerbi/src/comparison/join/state.rs",
            "crates/powerbi/src/comparison/join/result.rs",
            "crates/powerbi/src/comparison/join/result/projection.rs",
            "crates/powerbi/src/comparison/values.rs",
            "crates/powerbi/src/comparison/values/matching.rs",
            "crates/powerbi/src/comparison/values/seam.rs",
            "crates/powerbi/src/comparison/values/window.rs",
        ]
    );
    let out = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
    let card = run_fixture(
        input(&fixture(), out.path(), ReportCapture::Missing),
        || {},
        |p, e| p.compare_offline(e, &mut Offline),
    );
    let ScorecardSource::Report { report } = card.source else {
        panic!("report card")
    };
    assert_eq!(
        report.rules_print,
        rfm_run::rules::report_rules_print(RULES)
    );
    for (i, (path, _)) in RULES.iter().enumerate() {
        let mut changed = RULES.to_vec();
        changed[i].1 = b"changed comparison rule";
        assert_ne!(
            report.rules_print,
            rfm_run::rules::report_rules_print(&changed),
            "{path}"
        );
    }
}
