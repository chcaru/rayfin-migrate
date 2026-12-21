//! Project selection, confinement and file-layer refusals.

#![allow(clippy::unwrap_used, reason = "fixtures and assertions may panic")]

use std::fs;

use rfm_powerbi::{Bound, Entry, Limits, ModelBinding, codes, open, open_with};
use rfm_testkit::powerbi::{
    ABSOLUTE_MODEL_PATHS, ENTRY, INVENTED_CONNECTION, INVENTED_MULTILINE_CONNECTION, REPORT, Tree,
    VERSION, WRAPPER, schema, wrapper,
};
use serde_json::json;

#[test]
fn project_and_explicit_entries_agree() {
    let tree = Tree::project();
    let selected = open(tree.root(), Entry::Project).unwrap();
    assert_eq!(selected, open(tree.root(), Entry::Shortcut(ENTRY)).unwrap());
    assert_eq!(selected, open(tree.root(), Entry::Report(WRAPPER)).unwrap());
    assert_eq!(selected.report.as_str(), "Example.Report");
    assert!(
        matches!(selected.model, ModelBinding::Local { path, present: true }
        if path.as_str() == "Example.SemanticModel")
    );
    tree.json(
        REPORT,
        &json!({"$schema": schema("report", "3.3.0"), "themeCollection": {"baseTheme": null}}),
    );
    assert_ne!(
        selected.content_key,
        open(tree.root(), Entry::Project).unwrap().content_key
    );
}

#[test]
fn connection_text_is_not_retained_or_part_of_the_key() {
    let tree = Tree::project();
    tree.json(
        WRAPPER,
        &wrapper(json!({"byPath": null, "byConnection": {"connectionString": ""}})),
    );
    let first = open(tree.root(), Entry::Project).unwrap();
    assert!(
        matches!(&first.model, ModelBinding::External { code } if *code == codes::EXTERNAL_MODEL)
    );
    tree.json(
        WRAPPER,
        &wrapper(json!({"byConnection": {"connectionString": INVENTED_MULTILINE_CONNECTION}})),
    );
    let second = open(tree.root(), Entry::Project).unwrap();
    assert_eq!(first, second);
    assert!(!serde_json::to_string(&second).unwrap().contains("invented"));
}

#[test]
fn documents_the_invented_connection_and_absolute_path_values() {
    let readme = include_str!("README.md");
    for value in std::iter::once("\"\"")
        .chain([INVENTED_MULTILINE_CONNECTION, INVENTED_CONNECTION])
        .chain(ABSOLUTE_MODEL_PATHS)
    {
        assert!(readme.contains(&format!("`{}`", value.replace('\n', "\\n"))));
    }
}

#[test]
fn legacy_and_conflicting_layouts_do_not_read_the_legacy_body() {
    let tree = Tree::project();
    tree.bytes("Example.Report/report.json", b"not JSON");
    assert_eq!(
        open(tree.root(), Entry::Project).unwrap_err().code(),
        codes::UNSUPPORTED_LAYOUT
    );
    fs::remove_dir_all(tree.root().join("Example.Report").join("definition")).unwrap();
    assert_eq!(
        open(tree.root(), Entry::Project).unwrap_err().code(),
        codes::LEGACY_LAYOUT
    );
}

#[test]
fn exact_schema_and_payload_versions_are_required() {
    let tree = Tree::project();
    tree.json(
        VERSION,
        &json!({"$schema": schema("versionMetadata", "1.0.1"), "version": "2.0.0"}),
    );
    let err = open(tree.root(), Entry::Project).unwrap_err();
    assert_eq!(err.code(), codes::UNSUPPORTED_VERSION);
    assert_eq!(err.location.unwrap().path, "/$schema");
    tree.json(
        VERSION,
        &json!({"$schema": schema("versionMetadata", "1.0.0"), "version": "2.0.1"}),
    );
    assert_eq!(
        open(tree.root(), Entry::Project)
            .unwrap_err()
            .location
            .unwrap()
            .path,
        "/version"
    );
    tree.json(VERSION, &json!({"version": "2.0.0"}));
    assert_eq!(
        open(tree.root(), Entry::Project).unwrap_err().code(),
        codes::INVALID_VALUE
    );
}

#[test]
fn part_names_and_shortcut_suffix_match_exactly() {
    let tree = Tree::project();
    let report = fs::read(tree.root().join(REPORT)).unwrap();
    let renamed = "Example.Report/definition/Report.json";
    tree.remove(REPORT);
    tree.bytes(renamed, &report);
    assert_eq!(
        open(tree.root(), Entry::Project).unwrap_err().code(),
        codes::PART_UNAVAILABLE
    );
    tree.remove(renamed);
    tree.bytes(REPORT, &report);
    let shortcut = fs::read(tree.root().join(ENTRY)).unwrap();
    tree.remove(ENTRY);
    tree.bytes("Example.PBIP", &shortcut);
    for entry in [Entry::Project, Entry::Shortcut(ENTRY)] {
        assert_eq!(
            open(tree.root(), entry).unwrap_err().code(),
            codes::PART_UNAVAILABLE
        );
    }
}

#[cfg(target_os = "linux")]
#[test]
fn refuses_selected_paths_when_either_name_collides() {
    let tree = Tree::project();
    tree.bytes("Example.PBIP", b"not JSON");
    for entry in [Entry::Project, Entry::Shortcut(ENTRY)] {
        let error = open(tree.root(), entry).unwrap_err();
        assert_eq!(error.code(), codes::UNSAFE_PATH);
        assert_eq!(error.location.unwrap().document.unwrap().as_str(), ENTRY);
    }
    open(tree.root(), Entry::Report(WRAPPER)).unwrap();

    tree.bytes("Example.Report/definition/Report.json", b"not JSON");
    let error = open(tree.root(), Entry::Report(WRAPPER)).unwrap_err();
    assert_eq!(error.code(), codes::UNSAFE_PATH);
    assert_eq!(error.location.unwrap().document.unwrap().as_str(), REPORT);
}

#[test]
fn unsafe_model_pointer_is_not_followed() {
    let tree = Tree::project();
    for path in [
        "../../Example.SemanticModel",
        "../CON.SemanticModel",
        "../Example.SemanticModel.",
    ]
    .into_iter()
    .chain(ABSOLUTE_MODEL_PATHS)
    {
        tree.json(WRAPPER, &wrapper(json!({"byPath": {"path": path}})));
        let error = open(tree.root(), Entry::Project).unwrap_err();
        assert_eq!(error.code(), codes::UNSAFE_PATH);
        assert!(!format!("{error:?}").contains(path));
    }
}

#[cfg(unix)]
#[test]
fn link_is_not_opened() {
    let tree = Tree::project();
    tree.remove(REPORT);
    std::os::unix::fs::symlink("../definition.pbir", tree.root().join(REPORT)).unwrap();
    assert_eq!(
        open(tree.root(), Entry::Project).unwrap_err().code(),
        codes::UNSAFE_PATH
    );
}

#[cfg(windows)]
#[test]
fn windows_failed_part_open_is_unavailable() {
    use std::os::windows::fs::OpenOptionsExt as _;

    use rfm_powerbi::open_inventory;
    use rfm_testkit::powerbi::{PAGES, card, page, put_page, put_visual, visual};

    let tree = Tree::project();
    put_page(&tree, "home", &page("home", "Home"));
    put_visual(&tree, "home", "held", &card());
    put_visual(
        &tree,
        "home",
        "sibling",
        &visual("sibling", json!({"visualType": "card"})),
    );
    let selected = format!("{PAGES}/home/visuals/held/visual.json");
    let host = tree.root().join(&selected);
    let mut options = fs::File::options();
    options.read(true).share_mode(0);
    let held = options.open(&host).unwrap();
    assert!(fs::symlink_metadata(&host).unwrap().is_file());
    let inventory = open_inventory(tree.root(), Entry::Project).unwrap();
    drop(held);

    assert!(inventory.report_status.read);
    let page = &inventory.pages[0];
    assert!(page.status.read);
    assert_eq!(page.visuals.len(), 2);
    assert!(page.visuals.iter().any(|visual| {
        !visual.status.read && visual.status.refused_by == Some(codes::PART_UNAVAILABLE)
    }));
    assert!(page.visuals.iter().any(|visual| {
        visual.status.read
            && visual
                .name
                .as_ref()
                .is_some_and(|name| name.as_str() == "sibling")
    }));
    assert!(inventory.diagnostics.iter().any(|diagnostic| {
        diagnostic.code == codes::PART_UNAVAILABLE
            && diagnostic
                .location
                .as_ref()
                .and_then(|location| location.document.as_ref())
                .is_some_and(|document| document.as_str() == selected)
    }));
}

#[cfg(windows)]
#[test]
fn windows_link_is_not_opened() {
    use std::{
        io::{self, Write as _},
        os::windows::fs::symlink_file,
    };

    const ERROR_PRIVILEGE_NOT_HELD: i32 = 1314;
    const REQUIRE_FIXTURES: &str = "RFM_PBI_REQUIRE_WINDOWS_FIXTURES";
    let tree = Tree::project();
    let link = tree.root().join(REPORT);
    let target = link.with_file_name("target.json");
    fs::rename(&link, &target).unwrap();
    let target = fs::canonicalize(target).unwrap();
    match symlink_file(&target, &link) {
        Ok(()) => {}
        Err(error)
            if error.kind() == io::ErrorKind::PermissionDenied
                || error.raw_os_error() == Some(ERROR_PRIVILEGE_NOT_HELD) =>
        {
            if matches!(std::env::var(REQUIRE_FIXTURES).as_deref(), Ok("1")) {
                panic!(
                    "windows_link_is_not_opened: no permission to create a Windows symlink ({REQUIRE_FIXTURES}=1): {error}"
                );
            }
            let _ = writeln!(
                io::stderr().lock(),
                "SKIPPED windows_link_is_not_opened: no permission to create a Windows symlink. Set {REQUIRE_FIXTURES}=1 to fail instead."
            );
            return;
        }
        Err(error) => panic!("could not create the Windows test symlink: {error}"),
    }
    assert_eq!(
        open(tree.root(), Entry::Project).unwrap_err().code(),
        codes::UNSAFE_PATH
    );
}

#[cfg(windows)]
#[test]
fn windows_junction_at_a_file_position_is_unsafe() {
    let tree = Tree::project();
    tree.remove(REPORT);
    fs::create_dir(tree.root().join("Target")).unwrap();
    let report = REPORT.replace('/', "\\");
    let output = std::process::Command::new("cmd.exe")
        .current_dir(tree.root())
        .args(["/d", "/c", "mklink", "/J", &report, "Target"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "could not create the test junction\nstdout: {}\nstderr: {}",
        output.stdout.escape_ascii(),
        output.stderr.escape_ascii()
    );
    let outcome = open(tree.root(), Entry::Project);
    fs::remove_dir(tree.root().join(REPORT)).unwrap();
    let error = outcome.unwrap_err();
    assert_eq!(
        error.code(),
        codes::UNSAFE_PATH,
        "a directory junction at a report part must be refused as an unsafe path"
    );
    assert_eq!(error.location.unwrap().document.unwrap().as_str(), REPORT);
}

#[cfg(windows)]
#[test]
fn windows_directory_junction_is_not_opened() {
    let tree = Tree::project();
    let junction = tree.root().join("Example.Report");
    fs::rename(&junction, tree.root().join("ReportFixture")).unwrap();
    let output = std::process::Command::new("cmd.exe")
        .current_dir(tree.root())
        .args([
            "/d",
            "/c",
            "mklink",
            "/J",
            "Example.Report",
            "ReportFixture",
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "could not create the test junction\nstdout: {}\nstderr: {}",
        output.stdout.escape_ascii(),
        output.stderr.escape_ascii()
    );
    let outcome = open(tree.root(), Entry::Project);
    fs::remove_dir(&junction).unwrap();
    let error = outcome.unwrap_err();
    assert_eq!(error.code(), codes::UNSAFE_PATH);
    assert_eq!(
        error.location.unwrap().document.unwrap().as_str(),
        "Example.Report/report.json"
    );
}

#[test]
fn required_root_parts_are_not_salvaged() {
    let tree = Tree::project();
    tree.bytes(REPORT, b"{\n  \"a\": ");
    let err = open(tree.root(), Entry::Project).unwrap_err();
    assert_eq!(err.code(), codes::MALFORMED_JSON);
    assert_eq!(err.location.unwrap().line, 2);
    tree.remove(REPORT);
    assert_eq!(
        open(tree.root(), Entry::Project).unwrap_err().code(),
        codes::PART_UNAVAILABLE
    );
}

#[test]
fn a_utf8_bom_offsets_byte_spans_without_changing_columns() {
    let tree = Tree::project();
    let source = b"{\n  \"$schema\": \"unpinned\"\n}".as_slice();
    let with_bom = [b"\xEF\xBB\xBF".as_slice(), source].concat();
    let position = |bytes: &[u8]| {
        tree.bytes(REPORT, bytes);
        let error = open(tree.root(), Entry::Project).unwrap_err();
        assert_eq!(error.code(), codes::UNSUPPORTED_VERSION);
        error.location.unwrap()
    };
    let plain = position(source);
    let marked = position(&with_bom);
    assert_eq!((plain.line, plain.column), (2, 14));
    assert_eq!((marked.line, marked.column), (plain.line, plain.column));
    assert_eq!(marked.span.start, plain.span.start + 3);
    assert_eq!(marked.span.end, plain.span.end + 3);
    assert_eq!(
        &with_bom[marked.span.start as usize..marked.span.end as usize],
        b"\"unpinned\""
    );
}

#[test]
fn part_byte_limit_refuses_before_a_partial_open() {
    let tree = Tree::project();
    let part = fs::metadata(tree.root().join(WRAPPER)).unwrap().len();
    let entry = Entry::Report(WRAPPER);
    let limits = Limits {
        max_part_bytes: part,
        ..Limits::default()
    };
    open_with(tree.root(), entry, limits).unwrap();
    let limits = Limits {
        max_part_bytes: part - 1,
        ..limits
    };
    assert_eq!(
        open_with(tree.root(), entry, limits)
            .unwrap_err()
            .limit()
            .unwrap()
            .bound,
        Bound::PartBytes
    );
}

#[test]
fn directory_part_and_project_byte_limits_stop_at_the_configured_boundary() {
    let tree = Tree::project();
    let whole = [ENTRY, WRAPPER, VERSION, REPORT]
        .into_iter()
        .map(|name| fs::metadata(tree.root().join(name)).unwrap().len())
        .sum();
    let max = Limits {
        max_entries: 7,
        max_parts: 4,
        max_total_bytes: whole,
        max_path_depth: 3,
        max_path_bytes: VERSION.len() as u64,
        ..Limits::default()
    };
    open_with(tree.root(), Entry::Project, max).unwrap();
    for (limit, bound) in [
        (
            Limits {
                max_entries: max.max_entries - 1,
                ..max
            },
            Bound::Entries,
        ),
        (
            Limits {
                max_parts: 3,
                ..max
            },
            Bound::Parts,
        ),
        (
            Limits {
                max_total_bytes: whole - 1,
                ..max
            },
            Bound::TotalBytes,
        ),
        (
            Limits {
                max_path_depth: 2,
                ..max
            },
            Bound::PathDepth,
        ),
        (
            Limits {
                max_path_bytes: max.max_path_bytes - 1,
                ..max
            },
            Bound::PathBytes,
        ),
        (
            Limits {
                max_kept_bytes: 0,
                ..max
            },
            Bound::KeptBytes,
        ),
        (
            Limits {
                max_steps: 0,
                ..max
            },
            Bound::Steps,
        ),
    ] {
        let error = open_with(tree.root(), Entry::Project, limit).unwrap_err();
        assert_eq!(error.code(), codes::READ_LIMIT);
        assert_eq!(error.limit().unwrap().bound, bound);
    }
}
