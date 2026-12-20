//! `rayfin-migrate sources`, and what the commands that read a workbook say about a file that is
//! not a Tableau workbook: a file of another source the tool knows is refused by name before the
//! command runs, a file no source claims gets the command's own error and one more line, and a
//! Tableau workbook is read as before, whatever it is called.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test helpers may panic"
)]

use std::path::Path;
use std::process::{Command, Output};

use rfm_ir::source::{self, Source, SourceList, SourceStatus};
use rfm_testkit::{Fixture, SYNTHETIC_SOURCE_BUILD, SYNTHETIC_VERSION, TwbxBuilder, workbook_xml};
use serde_json::Value;

// What these tests say of a source other than Tableau workbooks is taken from the list, so that
// an entry can change (its status, its page, an extension, a source added) without a change
// here. The words of a refusal and of the note are stated once, on made-up sources, in the
// command-line crate's own tests (`crates/cli/src/sources.rs`); `refusal` and `note` below fill
// the same words with what the list holds.

/// The source whose files the commands at the top level read.
const TABLEAU: &str = "tableau";

/// An extension that no source can declare, since a declared one is lowercase letters and
/// digits: a file under it is claimed by no source, whatever the list holds.
const UNCLAIMED: &str = "no-source";

/// Bytes that mean nothing, to follow a source's leading bytes in a file made for a test.
const FILLER: &[u8] = b"\x02\x00\x00\x00\xb5\x6e\x03\x62";

const LIST: &str = "`rayfin-migrate sources` lists every source and its state.";
const BY_BYTES: &str = "the file's first bytes";
const BY_NAME: &str = "the file's name";

/// The sources of the list that the commands at the top level do not read.
fn other_sources() -> Vec<&'static Source> {
    let others = source::sources().iter();
    others.filter(|source| source.id != TABLEAU).collect()
}

/// What a command says of a file of `source`, after the file's path.
fn refusal(source: &Source, recognised_by: &str) -> String {
    let Source { id, name, page, .. } = source;
    let state = match source.status {
        SourceStatus::Proposed => "a proposed source",
        SourceStatus::Planned => "a planned source",
        SourceStatus::InProgress => "a source in progress",
        SourceStatus::Supported => "a supported source",
    };
    if source.status.has_code() {
        format!(
            "is not read by this command: {name} are {state} (recognised by {recognised_by}), \
             read by the commands under `rayfin-migrate {id}`. See {page}; {LIST}"
        )
    } else {
        format!(
            "is not read yet: {name} are {state} (recognised by {recognised_by}), and nothing \
             reads them. See {page}; {LIST}"
        )
    }
}

/// What the note on a file that no source claims says, after the file's path.
fn note() -> String {
    let read: Vec<String> = source::sources()
        .iter()
        .filter(|source| source.id == TABLEAU)
        .map(|source| format!("{} ({})", source.name, source.dotted_extensions()))
        .collect();
    let others: Vec<String> = other_sources()
        .iter()
        .map(|source| format!("{} ({})", source.name, source.status))
        .collect();
    let others = match others.as_slice() {
        [] => String::new(),
        others => format!(" Other sources: {}.", others.join(", ")),
    };
    format!(
        "is not a file of any source the tool knows. This command reads {}.{others} \
         `rayfin-migrate sources` lists them with their pages.",
        read.join(", ")
    )
}

/// A name for a file of `source`: under its first extension, or bare when it declares none.
fn named(stem: &str, source: &Source) -> String {
    match source.extensions.first() {
        Some(extension) => format!("{stem}.{extension}"),
        None => stem.to_owned(),
    }
}

/// A name that no source claims.
fn unclaimed(stem: &str) -> String {
    format!("{stem}.{UNCLAIMED}")
}

/// For each of the leading bytes that another source declares: the source, and the contents of
/// a file that starts with them.
fn files_by_first_bytes() -> Vec<(&'static Source, Vec<u8>)> {
    let mut files = Vec::new();
    for source in other_sources() {
        for leading in &source.leading_bytes {
            let mut contents = leading.as_bytes().to_vec();
            contents.extend_from_slice(FILLER);
            files.push((source, contents));
        }
    }
    files
}

/// One file of a source that the commands at the top level do not read: its source, a name,
/// its contents and how it is recognised. By its first bytes where a source declares any, else
/// by its name; `None` when the list holds no such source.
fn a_file_of_another_source() -> Option<(&'static Source, String, Vec<u8>, &'static str)> {
    if let Some((source, contents)) = files_by_first_bytes().into_iter().next() {
        return Some((source, named("orders", source), contents, BY_BYTES));
    }
    let source = other_sources()
        .into_iter()
        .find(|source| !source.extensions.is_empty())?;
    let contents = an_archive_without_a_workbook().build();
    Some((source, named("report", source), contents, BY_NAME))
}
/// Every command that reads a workbook, with `W` where the workbook goes and `OUT` where a
/// directory to write to or to read a run from goes.
const WORKBOOK_COMMANDS: &[&[&str]] = &[
    &["inspect", "W"],
    &["extract", "W"],
    &["extract", "W", "--coverage"],
    &["resolve", "W"],
    &["resolve", "W", "--summary"],
    &["layout", "W"],
    &["visual", "W"],
    &["migrate", "plan", "W"],
    &[
        "migrate",
        "data",
        "W",
        "--view-url",
        "https://example.invalid/views/a/b",
    ],
    &["assemble", "W", "--out", "OUT"],
    &[
        "run",
        "W",
        "--view-url",
        "https://example.invalid/views/a/b",
        "--out",
        "OUT",
    ],
    &["fleet", "profile", "W", "--out", "OUT"],
    &["fabric", "stage", "W"],
    &["repair", "brief", "OUT", "--item", "i1", "--workbook", "W"],
];

fn rayfin_migrate(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_rayfin-migrate"))
        .args(args)
        // A command must refuse the file before it looks for a workspace or a token.
        .env_remove("RFM_FABRIC_WORKSPACE_ID")
        .env_remove("RFM_FABRIC_TOKEN")
        .env_remove("RFM_ONELAKE_TOKEN")
        .output()
        .expect("cannot run rayfin-migrate")
}

/// Runs a command line with `W` replaced by the workbook and `OUT` by a path beside it that
/// does not exist, in the fixture's own temporary directory.
fn with_workbook(line: &[&str], path: &Path) -> Output {
    let out = path.with_file_name("out");
    let (path, out) = (
        path.to_str().expect("UTF-8 temp path"),
        out.to_str().unwrap(),
    );
    let args: Vec<&str> = line
        .iter()
        .map(|&arg| match arg {
            "W" => path,
            "OUT" => out,
            other => other,
        })
        .collect();
    rayfin_migrate(&args)
}
fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).replace("\r\n", "\n")
}

fn stdout_json(output: &Output) -> Value {
    assert!(
        output.status.success(),
        "exit {:?}, stderr: {}",
        output.status,
        stderr(output)
    );
    serde_json::from_slice(&output.stdout).expect("stdout must be JSON")
}

/// Asserts that every workbook command refuses `fixture` with exactly `message`, on stderr
/// only, with exit code 1.
fn assert_refused_by_every_command(fixture: &Fixture, message: &str) {
    let expected = format!("error: {} {message}\n", fixture.path().display());
    for line in WORKBOOK_COMMANDS {
        let output = with_workbook(line, fixture.path());
        assert_eq!(output.status.code(), Some(1), "{line:?}");
        assert!(output.stdout.is_empty(), "{line:?}: stdout must stay empty");
        assert_eq!(stderr(&output), expected, "{line:?}");
    }
}

fn a_packaged_workbook() -> TwbxBuilder {
    TwbxBuilder::new()
        .file(
            "Book.twb",
            workbook_xml(SYNTHETIC_VERSION, SYNTHETIC_SOURCE_BUILD),
        )
        .file("Data/Extracts/a.hyper", vec![0_u8; 32])
}

/// A zip archive that holds no workbook, as a report saved in one file is.
fn an_archive_without_a_workbook() -> TwbxBuilder {
    TwbxBuilder::new()
        .file("Version", "1.28")
        .file("Report/Layout", "{}")
}

#[test]
fn sources_prints_the_list_of_sources_as_json() {
    let output = rayfin_migrate(&["sources"]);
    let json = stdout_json(&output);
    assert!(output.stderr.is_empty());
    assert!(
        output.stdout.ends_with(b"}\n"),
        "one document and a trailing newline"
    );
    assert_eq!(json, serde_json::to_value(SourceList::current()).unwrap());
    // The list is the one the library declares, and reads back as it.
    let read: SourceList = serde_json::from_value(json.clone()).unwrap();
    assert_eq!(read.sources, source::sources());

    // The source the commands at the top level read is the first.
    assert_eq!(json["sources"][0]["id"], TABLEAU);
}
#[test]
fn every_command_refuses_a_file_of_another_source_by_name_from_its_first_bytes() {
    for (source, contents) in files_by_first_bytes() {
        let fixture = Fixture::new(&named("orders", source), &contents);
        assert_refused_by_every_command(&fixture, &refusal(source, BY_BYTES));
    }
}

#[test]
fn a_file_with_another_sources_first_bytes_is_refused_whatever_it_is_called() {
    // Under a workbook's name, under no extension, under an extension of no source, and under
    // each other source's.
    let mut names = vec![
        "book.twbx".to_owned(),
        "book.twb".to_owned(),
        "orders".to_owned(),
        unclaimed("orders"),
    ];
    names.extend(other_sources().iter().map(|source| named("report", source)));
    for (source, contents) in files_by_first_bytes() {
        let message = refusal(source, BY_BYTES);
        for name in &names {
            let fixture = Fixture::new(name, &contents);
            let output = with_workbook(&["inspect", "W"], fixture.path());
            assert_eq!(output.status.code(), Some(1), "{name}");
            assert!(output.stdout.is_empty(), "{name}");
            let expected = format!("error: {} {message}\n", fixture.path().display());
            assert_eq!(stderr(&output), expected, "{name}");
        }
    }
}

#[test]
fn every_command_refuses_a_file_of_another_source_by_name_from_its_extension() {
    // A file under another source's name that its first bytes do not make that source's, and
    // that is not a workbook: an archive that holds none, as a report saved in one file is;
    // text, as a project file is; and a file that is empty or an archive cut short, which is
    // still named.
    let archive = an_archive_without_a_workbook().build();
    for source in other_sources() {
        let message = refusal(source, BY_NAME);
        for (index, extension) in source.extensions.iter().enumerate() {
            if index == 0 {
                let fixture = Fixture::new(&format!("report.{extension}"), &archive);
                assert_refused_by_every_command(&fixture, &message);
            }
            for (name, contents) in [
                (format!("report.{extension}"), archive.clone()),
                (
                    format!("REPORT.{}", extension.to_uppercase()),
                    br#"{ "version": "1.0" }"#.to_vec(),
                ),
                (format!("empty.{extension}"), Vec::new()),
                (format!("cut.{extension}"), archive[..40].to_vec()),
                (
                    format!("text.{extension}"),
                    b"definitely not an archive".to_vec(),
                ),
            ] {
                let fixture = Fixture::new(&name, &contents);
                let output = with_workbook(&["inspect", "W"], fixture.path());
                assert_eq!(output.status.code(), Some(1), "{name}");
                assert!(output.stdout.is_empty(), "{name}");
                let expected = format!("error: {} {message}\n", fixture.path().display());
                assert_eq!(stderr(&output), expected, "{name}");
            }
        }
    }
}

#[test]
fn every_command_refuses_a_template_package_by_name_from_its_extension() {
    // A template package is a zip archive, as a packaged workbook is: only its name says which
    // source it belongs to, and the Tableau reader finds no workbook in it. The words of the
    // refusal follow the state the source's entry is in.
    let access = source::source("access").expect("the source of a template package");
    let package = rfm_testkit::access::template_package();
    assert_refused_by_every_command(
        &package.write_temp("orders.accdt"),
        &refusal(access, BY_NAME),
    );
}

#[test]
fn a_tableau_workbook_under_another_sources_name_is_read_as_before() {
    let expected = {
        let fixture = a_packaged_workbook().write_temp("book.twbx");
        stdout_json(&with_workbook(&["inspect", "W"], fixture.path()))
    };
    // Under every extension of every other source, under none, and under one of no source.
    let mut names = vec!["book".to_owned(), unclaimed("book")];
    for source in other_sources() {
        names.extend(source.extensions.iter().map(|e| format!("book.{e}")));
    }
    for name in &names {
        let fixture = a_packaged_workbook().write_temp(name);
        let output = with_workbook(&["inspect", "W"], fixture.path());
        let mut report = stdout_json(&output);
        assert!(output.stderr.is_empty(), "{name}: {}", stderr(&output));
        assert_eq!(report["fileName"], name.as_str());
        report["fileName"] = expected["fileName"].clone();
        assert_eq!(report, expected, "{name}");
    }
    // A plain workbook too, through a command that reads all of it.
    let xml = workbook_xml(SYNTHETIC_VERSION, SYNTHETIC_SOURCE_BUILD);
    let plain = Fixture::new("book.twb", xml.as_bytes());
    let other_name = match other_sources().first() {
        Some(source) => named("book", source),
        None => unclaimed("book"),
    };
    let renamed = Fixture::new(&other_name, xml.as_bytes());
    let line = ["extract", "W", "--coverage"];
    let mut coverage = stdout_json(&with_workbook(&line, renamed.path()));
    coverage["fileName"] = Value::from("book.twb");
    assert_eq!(coverage, stdout_json(&with_workbook(&line, plain.path())));
}
#[test]
fn a_file_no_source_claims_gets_the_commands_own_error_and_a_note() {
    let neither = |name: &str| {
        format!(
            "cannot read workbook {{path}}: \"{name}\" is neither a packaged workbook (zip \
             archive) nor a workbook XML document"
        )
    };
    let cases: [(String, Vec<u8>, String); 4] = [
        (
            unclaimed("notes"),
            b"definitely not a workbook".to_vec(),
            neither(&unclaimed("notes")),
        ),
        ("notes".to_owned(), vec![0xFF; 200], neither("notes")),
        (
            unclaimed("archive"),
            an_archive_without_a_workbook().build(),
            "cannot read workbook {path}: the archive contains no .twb workbook".to_owned(),
        ),
        (
            unclaimed("page"),
            b"<document/>".to_vec(),
            "the root element is <document>, expected <workbook>".to_owned(),
        ),
    ];
    let note = note();
    for (name, contents, error) in cases {
        let fixture = Fixture::new(&name, &contents);
        let path = fixture.path().display().to_string();
        let output = with_workbook(&["inspect", "W"], fixture.path());
        assert_eq!(output.status.code(), Some(1), "{name}");
        assert!(output.stdout.is_empty(), "{name}");
        let expected = format!(
            "error: {}\nnote: {path} {note}\n",
            error.replace("{path}", &path)
        );
        assert_eq!(stderr(&output), expected, "{name}");
    }
}
#[test]
fn the_note_follows_the_error_of_every_command_that_needs_no_service() {
    let fixture = Fixture::new(&unclaimed("notes"), b"definitely not a workbook");
    let note = format!("note: {} {}", fixture.path().display(), note());
    // The commands that reach Microsoft Fabric are left out: they look for a workspace and a
    // token before they open the workbook, and a test must not. The note is written by `main`
    // after any command fails, so these show it for all.
    let offline = WORKBOOK_COMMANDS.iter().filter(|line| {
        !matches!(
            line[..2],
            ["migrate", "data"] | ["run", _] | ["fabric", "stage"]
        )
    });
    let mut ran = 0;
    for line in offline {
        // `repair brief` fails on its run directory before it opens the workbook; the note
        // still says what the file is.
        let output = with_workbook(line, fixture.path());
        assert_eq!(output.status.code(), Some(1), "{line:?}");
        assert!(output.stdout.is_empty(), "{line:?}");
        let text = stderr(&output);
        let lines: Vec<&str> = text.lines().collect();
        assert!(lines[0].starts_with("error: "), "{line:?}: {text}");
        assert_eq!(
            lines.last().copied(),
            Some(note.as_str()),
            "{line:?}: {text}"
        );
        assert_eq!(text.matches("note: ").count(), 1, "{line:?}: {text}");
        ran += 1;
    }
    assert_eq!(ran, WORKBOOK_COMMANDS.len() - 3);
}

#[test]
fn a_damaged_workbook_keeps_its_error_and_gets_no_note() {
    let two = TwbxBuilder::new()
        .file("A.twb", "<workbook/>")
        .file("B.twb", "<workbook/>");
    let cases: [(String, Vec<u8>, String); 5] = [
        (
            "garbage.twbx".to_owned(),
            b"definitely not a workbook".to_vec(),
            "cannot read workbook {path}: \"garbage.twbx\" is neither a packaged workbook (zip \
             archive) nor a workbook XML document"
                .to_owned(),
        ),
        (
            "empty.twbx".to_owned(),
            an_archive_without_a_workbook().build(),
            "cannot read workbook {path}: the archive contains no .twb workbook".to_owned(),
        ),
        (
            "other-root.twb".to_owned(),
            b"<document/>".to_vec(),
            "the root element is <document>, expected <workbook>".to_owned(),
        ),
        // No source claims these names, and the reader still takes each for a workbook.
        (
            unclaimed("two"),
            two.build(),
            "cannot read workbook {path}: the archive contains more than one .twb workbook: \
             A.twb, B.twb"
                .to_owned(),
        ),
        (
            unclaimed("utf16"),
            b"\xFF\xFE<\x00w\x00".to_vec(),
            format!(
                "cannot read workbook {{path}}: \"{}\" is encoded as UTF-16; only UTF-8 is \
                 supported",
                unclaimed("utf16")
            ),
        ),
    ];
    for (name, contents, error) in cases {
        let fixture = Fixture::new(&name, &contents);
        let path = fixture.path().display().to_string();
        let output = with_workbook(&["inspect", "W"], fixture.path());
        assert_eq!(output.status.code(), Some(1), "{name}");
        assert!(output.stdout.is_empty(), "{name}");
        let expected = format!("error: {}\n", error.replace("{path}", &path));
        assert_eq!(stderr(&output), expected, "{name}");
    }
}
/// The note is decided from the name of the XML's root element, read from the start of the
/// file: the file is not parsed again for it. So XML that is not a workbook gets the note
/// whatever follows its root, and a workbook gets none however it is damaged.
#[test]
fn the_note_on_xml_goes_by_the_root_element_and_nothing_after_it() {
    let malformed = "the workbook is not well-formed XML (line 1, column ";
    let said = note();
    for (stem, contents, note) in [
        ("page", "<document><a></b></document>", true),
        ("page", "<document>&nothing;", true),
        ("book", "<workbook><a></b></workbook>", false),
        ("book", "<workbook>&nothing;", false),
    ] {
        let fixture = Fixture::new(&unclaimed(stem), contents.as_bytes());
        let path = fixture.path().display().to_string();
        let output = with_workbook(&["extract", "W"], fixture.path());
        assert_eq!(output.status.code(), Some(1), "{contents}");
        assert!(output.stdout.is_empty(), "{contents}");
        let text = stderr(&output);
        let lines: Vec<&str> = text.lines().collect();
        let error = format!("error: cannot extract workbook {path}: {malformed}");
        assert!(lines[0].starts_with(&error), "{contents}: {text}");
        if note {
            assert_eq!(lines[1..], [format!("note: {path} {said}")], "{contents}");
        } else {
            assert_eq!(lines.len(), 1, "{contents}: {text}");
        }
    }
}

/// The extractor accepts 50,000,000 XML nodes and refuses a document with more. Such a file
/// is refused by the command with its own error, and the note that follows costs nothing
/// more: what comes after the limit here is not XML at all, so a second parse of the file
/// would fail and leave no note. `inspect` holds a workbook to the same limit, so it refuses
/// the file in the same words and never reaches what follows either.
#[test]
#[ignore = "writes a 200 MB file and holds 50 million XML nodes in memory, about two minutes: run with --ignored"]
fn a_file_over_the_node_limit_exits_1_with_the_commands_own_error() {
    use std::io::Write as _;

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(unclaimed("page"));
    let mut file = std::io::BufWriter::new(std::fs::File::create(&path).unwrap());
    file.write_all(b"<document>").unwrap();
    let million = "<a/>".repeat(1_000_000);
    for _ in 0..50 {
        file.write_all(million.as_bytes()).unwrap();
    }
    file.write_all(b"<a/><<< not XML").unwrap();
    file.into_inner().unwrap().sync_all().unwrap();

    let refusal = "the workbook has more than 50000000 XML nodes";
    let shown = path.display().to_string();
    for (command, error) in [
        (
            "extract",
            format!("cannot extract workbook {shown}: {refusal}"),
        ),
        ("inspect", refusal.to_owned()),
    ] {
        let output = with_workbook(&[command, "W"], &path);
        assert_eq!(output.status.code(), Some(1), "{command}");
        assert!(output.stdout.is_empty(), "{command}");
        assert_eq!(
            stderr(&output),
            format!("error: {error}\nnote: {shown} {}\n", note()),
            "{command}"
        );
    }
}

#[test]
fn a_missing_file_and_a_directory_keep_the_commands_own_error() {
    let dir = tempfile::tempdir().unwrap();
    // Under a workbook's name, each other source's, and no source's.
    let mut names = vec!["missing.twbx".to_owned(), unclaimed("missing")];
    names.extend(
        other_sources()
            .iter()
            .map(|source| named("missing", source)),
    );
    for name in &names {
        let path = dir.path().join(name);
        let output = with_workbook(&["inspect", "W"], &path);
        assert_eq!(output.status.code(), Some(1), "{name}");
        let text = stderr(&output);
        let start = format!(
            "error: cannot read workbook {0}: cannot open {0}: ",
            path.display()
        );
        assert!(text.starts_with(&start), "{name}: {text}");
        assert_eq!(text.lines().count(), 1, "{name}: {text}");
    }
    let folder = dir.path().join(match other_sources().first() {
        Some(source) => named("Sales", source),
        None => unclaimed("Sales"),
    });
    std::fs::create_dir(&folder).unwrap();
    let output = with_workbook(&["inspect", "W"], &folder);
    assert_eq!(output.status.code(), Some(1));
    let text = stderr(&output);
    assert!(text.starts_with("error: cannot read workbook "), "{text}");
    assert_eq!(text.lines().count(), 1, "{text}");
}

#[test]
fn several_workbooks_are_all_checked_before_any_is_read() {
    let good = Fixture::new(
        "book.twb",
        workbook_xml(SYNTHETIC_VERSION, SYNTHETIC_SOURCE_BUILD).as_bytes(),
    );
    // With no other source in the list there is nothing to refuse.
    let Some((source, name, contents, recognised_by)) = a_file_of_another_source() else {
        return;
    };
    let other = Fixture::new(&name, &contents);
    let output = rayfin_migrate(&[
        "migrate",
        "plan",
        good.path().to_str().unwrap(),
        other.path().to_str().unwrap(),
    ]);
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    let expected = format!(
        "error: {} {}\n",
        other.path().display(),
        refusal(source, recognised_by)
    );
    assert_eq!(stderr(&output), expected);
}

/// `fleet organize` profiles each workbook in a child process, the hidden `fleet
/// organize-profile`, which answers for any file with a profile that records why the file could
/// not be read. That contract stands: the child is not stopped before it writes its profile.
#[test]
fn the_hidden_child_command_still_writes_its_profile_for_any_file() {
    // A file no source claims, and a file of each other source: by its first bytes, by its name.
    let mut files = vec![(unclaimed("notes"), b"definitely not a workbook".to_vec())];
    for (source, contents) in files_by_first_bytes() {
        files.push((named("orders", source), contents));
    }
    for source in other_sources() {
        files.push((
            named("report", source),
            an_archive_without_a_workbook().build(),
        ));
    }
    for (name, contents) in files {
        let fixture = Fixture::new(&name, &contents);
        let profile = fixture.dir().join("profile.json");
        let output = rayfin_migrate(&[
            "fleet",
            "organize-profile",
            fixture.path().to_str().unwrap(),
            "--out",
            profile.to_str().unwrap(),
        ]);
        assert!(output.status.success(), "{name}: {}", stderr(&output));
        assert!(!stderr(&output).contains("note: "), "{name}");
        let written: Value = serde_json::from_slice(&std::fs::read(&profile).unwrap()).unwrap();
        assert_eq!(written["file"], name.as_str());
        assert!(written["error"].is_string(), "{name}: {written}");
    }
}
/// The check before a command runs must never refuse what the Tableau reader would read: no
/// source's leading bytes may begin a file the reader accepts.
#[test]
fn no_leading_bytes_begin_a_file_the_tableau_reader_takes() {
    let limits = rfm_tableau::Limits::default();
    for source in source::sources() {
        for leading in &source.leading_bytes {
            let mut bytes = leading.as_bytes().to_vec();
            bytes.extend_from_slice(&[0_u8; 512]);
            let read = rfm_tableau::read(std::io::Cursor::new(&bytes), "file", &limits);
            assert!(
                matches!(read, Err(rfm_tableau::Error::UnrecognizedFormat { .. })),
                "{}: {read:?}",
                source.id
            );
        }
    }
}
