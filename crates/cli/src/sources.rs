//! `rayfin-migrate sources`, and what a command says about a file that is not a Tableau workbook.
//!
//! The commands at the top level read Tableau workbooks: Tableau was the first source, so its
//! commands carry no source name. Every one of them names the file it reads `workbook` (or
//! `workbooks`), and `main` checks those files here, around the command and never inside it
//! (a hidden command, which only the tool itself runs, is left alone):
//!
//! - before the command runs, [`admit`] refuses a file of another source the tool knows
//!   (`rfm_ir::source`), by name, with the page to read;
//! - after the command has failed, [`unknown_note`] adds one line for a file no source claims
//!   and that is not a Tableau workbook, saying which sources there are.
//!
//! Neither changes what a command does with a Tableau workbook: a file that the Tableau reader
//! can read is never refused, whatever it is called, and nothing here runs once a command has
//! succeeded.

use std::io::Read as _;
use std::path::{Path, PathBuf};

use clap::ArgMatches;
use rfm_ir::source::{self, HEAD_BYTES, RecognizedBy, Source, SourceList, SourceStatus};

/// The source whose files the commands at the top level read.
const READ_AT_THE_TOP_LEVEL: &str = "tableau";

/// Arguments of `sources`.
#[derive(Debug, clap::Args)]
pub struct Args {}

/// Prints every source the tool knows, with its state, how its files are recognised and its
/// page.
pub fn run(_args: &Args) -> anyhow::Result<()> {
    crate::print_json(&SourceList::current())
}

/// The files a command line names as workbooks: the values of the arguments called `workbook`
/// and `workbooks`, of the command and of its subcommands at any depth, in that order.
///
/// A hidden subcommand names none. Hidden commands are the tool's own child processes, and
/// each keeps its contract with its parent: `fleet organize-profile` writes a profile that
/// records why a file could not be read, and must go on doing so for any file.
pub fn workbook_arguments(command: &clap::Command, matches: &ArgMatches) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut level = Some((command, matches));
    while let Some((command, matches)) = level {
        // An argument a command does not have, or one of another type, is an error here, not a
        // panic: such a command names no workbook.
        if let Ok(Some(path)) = matches.try_get_one::<PathBuf>("workbook") {
            found.push(path.clone());
        }
        if let Ok(Some(paths)) = matches.try_get_many::<PathBuf>("workbooks") {
            found.extend(paths.cloned());
        }
        level = matches.subcommand().and_then(|(name, sub_matches)| {
            let sub_command = command.find_subcommand(name)?;
            (!sub_command.is_hide_set()).then_some((sub_command, sub_matches))
        });
    }
    found
}
/// Refuses a file of a source the tool knows and the commands at the top level do not read.
///
/// A file whose first bytes are another source's is refused at once: no Tableau workbook starts
/// with them. A file that only has another source's extension is refused only when the Tableau
/// reader cannot read it, so that a workbook under another name is read as it always was. A
/// path that is not a readable file is left to the command, which says what is wrong with it.
///
/// # Errors
///
/// The refusal, naming the source, its state and its page.
pub fn admit(path: &Path) -> anyhow::Result<()> {
    admit_among(source::sources(), path)
}

/// [`admit`], given the sources there are.
fn admit_among(sources: &[Source], path: &Path) -> anyhow::Result<()> {
    let Some(head) = read_head(path) else {
        return Ok(());
    };
    let Some(recognition) = source::recognize_among(sources, &file_name(path), &head) else {
        return Ok(());
    };
    if recognition.source.id == READ_AT_THE_TOP_LEVEL {
        return Ok(());
    }
    if recognition.by == RecognizedBy::Extension && rfm_tableau::open(path).is_ok() {
        return Ok(());
    }
    anyhow::bail!("{}", refusal(path, recognition.source, recognition.by))
}

/// After a command failed: one line about a file that no source claims and that is not a
/// Tableau workbook either, or `None` when the file is not the reason.
pub fn unknown_note(path: &Path) -> Option<String> {
    unknown_note_among(source::sources(), path)
}

/// [`unknown_note`], given the sources there are.
fn unknown_note_among(sources: &[Source], path: &Path) -> Option<String> {
    let head = read_head(path)?;
    let claimed = source::recognize_among(sources, &file_name(path), &head).is_some();
    if claimed || !is_no_workbook(path) {
        return None;
    }
    Some(unknown(path, sources))
}

/// Whether the file is not a workbook at all: the Tableau reader says that it is neither a zip
/// archive nor XML, or an archive that holds no `.twb`, or it is XML whose root is not
/// `<workbook>`. A workbook that is damaged, too large or in another encoding is still a
/// workbook.
///
/// The file is opened under the reader's limits and its XML is not parsed: this runs after a
/// command has failed, on a file that may be the reason, so it must cost no more than reading
/// the file did.
fn is_no_workbook(path: &Path) -> bool {
    match rfm_tableau::open(path) {
        Err(rfm_tableau::Error::UnrecognizedFormat { .. } | rfm_tableau::Error::NoWorkbook) => true,
        Err(_) => false,
        Ok(raw) => root_element_name(&raw.xml).is_some_and(|name| name != "workbook"),
    }
}

/// The local name of an XML document's root element, read from the document's start and no
/// further than the root's start tag. No tree is built, so nothing after that tag is looked at,
/// however much there is and whether or not it is well formed.
///
/// `None` when the name cannot be told this way: something other than the XML declaration,
/// comments, processing instructions and white space comes before the root (a document type
/// declaration, which the reader refuses, is one such thing), or the root's tag is cut short.
fn root_element_name(xml: &str) -> Option<&str> {
    let mut rest = xml.strip_prefix('\u{FEFF}').unwrap_or(xml);
    loop {
        rest = rest.trim_start_matches([' ', '\t', '\r', '\n']);
        if let Some(instruction) = rest.strip_prefix("<?") {
            rest = &instruction[instruction.find("?>")? + 2..];
        } else if let Some(comment) = rest.strip_prefix("<!--") {
            rest = &comment[comment.find("-->")? + 3..];
        } else {
            break;
        }
    }
    let tag = rest.strip_prefix('<')?;
    let end = tag.find(|c: char| c.is_whitespace() || matches!(c, '>' | '/'))?;
    let name = &tag[..end];
    let local = name.rsplit_once(':').map_or(name, |(_prefix, local)| local);
    // Markup that is not a start tag (`<!DOCTYPE`, `</a>`, `<>`) has no name here.
    let starts_a_name = local
        .chars()
        .next()
        .is_some_and(|c| c.is_alphabetic() || c == '_');
    (starts_a_name && !local.contains(['<', '&', '"', '\'', '=', '!', '?'])).then_some(local)
}

/// The first [`HEAD_BYTES`] bytes of a regular file, fewer when it is shorter; `None` when the
/// path is not a file or cannot be read.
fn read_head(path: &Path) -> Option<Vec<u8>> {
    let file = std::fs::File::open(path).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut head = Vec::with_capacity(HEAD_BYTES);
    file.take(HEAD_BYTES as u64).read_to_end(&mut head).ok()?;
    Some(head)
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// What [`admit`] says about a file of `source`.
fn refusal(path: &Path, source: &Source, by: RecognizedBy) -> String {
    let file = path.display();
    let Source { id, name, page, .. } = source;
    let state = match source.status {
        SourceStatus::Proposed => "a proposed source",
        SourceStatus::Planned => "a planned source",
        SourceStatus::InProgress => "a source in progress",
        SourceStatus::Supported => "a supported source",
    };
    let by = match by {
        RecognizedBy::LeadingBytes => "the file's first bytes",
        RecognizedBy::Extension => "the file's name",
    };
    let list = "`rayfin-migrate sources` lists every source and its state";
    if source.status.has_code() {
        format!(
            "{file} is not read by this command: {name} are {state} (recognised by {by}), read \
             by the commands under `rayfin-migrate {id}`. See {page}; {list}."
        )
    } else {
        format!(
            "{file} is not read yet: {name} are {state} (recognised by {by}), and nothing reads \
             them. See {page}; {list}."
        )
    }
}

/// What [`unknown_note`] says, given the sources there are.
fn unknown(path: &Path, sources: &[Source]) -> String {
    let read: Vec<String> = sources
        .iter()
        .filter(|source| source.id == READ_AT_THE_TOP_LEVEL)
        .map(|source| format!("{} ({})", source.name, source.dotted_extensions()))
        .collect();
    let others: Vec<String> = sources
        .iter()
        .filter(|source| source.id != READ_AT_THE_TOP_LEVEL)
        .map(|source| format!("{} ({})", source.name, source.status))
        .collect();
    let mut note = format!(
        "{} is not a file of any source the tool knows. This command reads {}.",
        path.display(),
        read.join(", ")
    );
    if !others.is_empty() {
        note.push_str(&format!(" Other sources: {}.", others.join(", ")));
    }
    note.push_str(" `rayfin-migrate sources` lists them with their pages.");
    note
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory as _;

    use super::*;

    // What these tests state of a source is stated of made-up ones. The real list changes as
    // its sources move on, and such a change must not need a test changed.

    fn a_source(status: SourceStatus) -> Source {
        Source {
            id: "ledger".to_owned(),
            name: "Ledger files".to_owned(),
            status,
            extensions: vec!["ldg".to_owned()],
            leading_bytes: Vec::new(),
            diagnostic_areas: Vec::new(),
            page: "docs/sources/ledger.md".to_owned(),
        }
    }

    /// The start of a file of the made-up `ledger` source.
    const LEDGER: &[u8] = b"\x00\x01LEDGER\x00";

    /// A list of made-up sources beside the one the commands at the top level read, which is
    /// taken from the real list: a proposed one recognised by its first bytes or its name, and
    /// one in progress recognised by its name.
    fn made_up() -> Vec<Source> {
        let read = source::source(READ_AT_THE_TOP_LEVEL)
            .expect("declared")
            .clone();
        let ledger = Source {
            leading_bytes: vec![source::LeadingBytes::new(LEDGER)],
            ..a_source(SourceStatus::Proposed)
        };
        let journal = Source {
            id: "journal".to_owned(),
            name: "Journal files".to_owned(),
            extensions: vec!["jrn".to_owned()],
            page: "docs/sources/journal.md".to_owned(),
            ..a_source(SourceStatus::InProgress)
        };
        vec![read, ledger, journal]
    }

    /// An extension no source can declare: a declared one is lowercase letters and digits.
    const UNCLAIMED: &str = "no-source";

    #[test]
    fn a_refusal_names_the_source_its_state_how_it_was_recognised_and_its_page() {
        let path = Path::new("books/2025.ldg");
        assert_eq!(
            refusal(
                path,
                &a_source(SourceStatus::Proposed),
                RecognizedBy::LeadingBytes
            ),
            "books/2025.ldg is not read yet: Ledger files are a proposed source (recognised by \
             the file's first bytes), and nothing reads them. See docs/sources/ledger.md; \
             `rayfin-migrate sources` lists every source and its state."
        );
        assert_eq!(
            refusal(
                path,
                &a_source(SourceStatus::Planned),
                RecognizedBy::Extension
            ),
            "books/2025.ldg is not read yet: Ledger files are a planned source (recognised by \
             the file's name), and nothing reads them. See docs/sources/ledger.md; \
             `rayfin-migrate sources` lists every source and its state."
        );
    }

    #[test]
    fn a_refusal_of_a_source_with_code_points_at_its_own_commands() {
        let path = Path::new("2025.ldg");
        assert_eq!(
            refusal(
                path,
                &a_source(SourceStatus::InProgress),
                RecognizedBy::Extension
            ),
            "2025.ldg is not read by this command: Ledger files are a source in progress \
             (recognised by the file's name), read by the commands under `rayfin-migrate \
             ledger`. See docs/sources/ledger.md; `rayfin-migrate sources` lists every source \
             and its state."
        );
        let supported = refusal(
            path,
            &a_source(SourceStatus::Supported),
            RecognizedBy::Extension,
        );
        assert!(supported.contains("are a supported source"), "{supported}");
        assert!(
            supported.contains("under `rayfin-migrate ledger`"),
            "{supported}"
        );
    }

    #[test]
    fn the_note_on_an_unknown_file_lists_the_sources_there_are() {
        let sources = made_up();
        // The first is the real one the commands read, named as its entry names it.
        let read = format!("{} ({})", sources[0].name, sources[0].dotted_extensions());
        assert_eq!(
            unknown(Path::new("notes.bin"), &sources),
            format!(
                "notes.bin is not a file of any source the tool knows. This command reads \
                 {read}. Other sources: Ledger files (proposed), Journal files (in progress). \
                 `rayfin-migrate sources` lists them with their pages."
            )
        );
        assert_eq!(
            unknown(Path::new("notes.bin"), &sources[..1]),
            format!(
                "notes.bin is not a file of any source the tool knows. This command reads \
                 {read}. `rayfin-migrate sources` lists them with their pages."
            )
        );
    }

    #[test]
    fn a_file_of_another_source_is_refused_and_a_workbook_never_is() {
        let sources = made_up();
        let dir = tempfile::tempdir().unwrap();
        let file = |name: &str, contents: &[u8]| {
            let path = dir.path().join(name);
            std::fs::write(&path, contents).unwrap();
            path
        };
        let said = |path: &Path| {
            let shown = format!("{} ", path.display());
            admit_among(&sources, path).map_err(|error| {
                let text = error.to_string();
                text.strip_prefix(&shown).map(str::to_owned).unwrap_or(text)
            })
        };
        let by_bytes = "is not read yet: Ledger files are a proposed source (recognised by the \
                        file's first bytes), and nothing reads them. See docs/sources/ledger.md; \
                        `rayfin-migrate sources` lists every source and its state.";
        let by_name = by_bytes.replace("first bytes", "name");
        let in_progress = "is not read by this command: Journal files are a source in progress \
                           (recognised by the file's name), read by the commands under \
                           `rayfin-migrate journal`. See docs/sources/journal.md; \
                           `rayfin-migrate sources` lists every source and its state.";
        let workbook = b"<workbook/>";

        // Its first bytes decide, whatever the file is called.
        let mut ledger = LEDGER.to_vec();
        ledger.extend_from_slice(b" and the rest");
        for name in [
            "2025.ldg",
            "2025",
            "book.twbx",
            "2025.jrn",
            "2025.no-source",
        ] {
            assert_eq!(
                said(&file(name, &ledger)),
                Err(by_bytes.to_owned()),
                "{name}"
            );
        }
        // Its name decides only when the file is not a workbook.
        for contents in [&b"not a workbook"[..], b"", &LEDGER[..4]] {
            assert_eq!(said(&file("2025.LDG", contents)), Err(by_name.clone()));
            assert_eq!(
                said(&file("2025.jrn", contents)),
                Err(in_progress.to_owned())
            );
        }
        assert_eq!(said(&file("2025.ldg", workbook)), Ok(()));
        assert_eq!(said(&file("2025.jrn", workbook)), Ok(()));
        // A file under a workbook's name, and one that no source claims, are the command's.
        for name in ["book.twb", "book.twbx", "notes", "notes.no-source"] {
            assert_eq!(said(&file(name, b"not a workbook")), Ok(()), "{name}");
        }
        // With no other source in the list, nothing is refused.
        let path = file("2025.ldg", &ledger);
        assert!(admit_among(&sources[..1], &path).is_ok());
    }

    #[test]
    fn the_note_is_for_a_file_no_source_claims_that_is_not_a_workbook() {
        let sources = made_up();
        let dir = tempfile::tempdir().unwrap();
        let file = |name: &str, contents: &[u8]| {
            let path = dir.path().join(name);
            std::fs::write(&path, contents).unwrap();
            path
        };
        for name in ["notes", "notes.no-source"] {
            let path = file(name, b"not a workbook");
            assert_eq!(
                unknown_note_among(&sources, &path),
                Some(unknown(&path, &sources)),
                "{name}"
            );
            // A workbook under that name is not the reason a command failed.
            assert_eq!(
                unknown_note_among(&sources, &file(name, b"<workbook/>")),
                None
            );
        }
        // A file some source claims gets no note: by its name, or by its first bytes.
        for name in ["book.twb", "2025.ldg", "2025.JRN"] {
            let path = file(name, b"not a workbook");
            assert_eq!(unknown_note_among(&sources, &path), None, "{name}");
        }
        assert_eq!(unknown_note_among(&sources, &file("notes", LEDGER)), None);
        // The same file is no source's once the list no longer holds its source.
        let path = file("2025.ldg", b"not a workbook");
        assert!(unknown_note_among(&sources[..1], &path).is_some());
    }

    #[test]
    fn the_source_read_at_the_top_level_is_declared() {
        let tableau = source::source(READ_AT_THE_TOP_LEVEL).expect("declared");
        assert_eq!(tableau.status, SourceStatus::Supported);
    }

    /// The command lines of every command that reads a workbook, with `W` for the workbook.
    /// A command that gains a `workbook` argument is found by the same lookup with no change
    /// here; this list is what shows that the lookup finds the ones there are.
    const WORKBOOK_COMMANDS: &[&[&str]] = &[
        &["inspect", "W"],
        &["extract", "W"],
        &["extract", "W", "--coverage"],
        &["resolve", "W"],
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
        &["assemble", "W", "--capture", "capture.json", "--out", "out"],
        &[
            "run",
            "W",
            "--view-url",
            "https://example.invalid/views/a/b",
            "--out",
            "out",
        ],
        &["fleet", "profile", "W", "--out", "out"],
        &["fabric", "stage", "W", "--lakehouse", "lake"],
        &["repair", "brief", "run", "--item", "i1", "--workbook", "W"],
    ];

    #[test]
    fn the_workbook_of_every_command_that_reads_one_is_found() {
        for line in WORKBOOK_COMMANDS {
            let args: Vec<&str> = std::iter::once("rayfin-migrate")
                .chain(
                    line.iter()
                        .map(|&arg| if arg == "W" { "some/book.twbx" } else { arg }),
                )
                .collect();
            let matches = crate::Cli::command()
                .try_get_matches_from(&args)
                .unwrap_or_else(|error| panic!("{line:?}: {error}"));
            assert_eq!(
                workbook_arguments(&crate::Cli::command(), &matches),
                [PathBuf::from("some/book.twbx")],
                "{line:?}"
            );
        }
    }

    #[test]
    fn several_workbooks_are_found_in_order_and_other_commands_name_none() {
        let command = crate::Cli::command;
        let matches = command()
            .try_get_matches_from(["rayfin-migrate", "migrate", "plan", "a.twb", "b.twbx"])
            .unwrap();
        assert_eq!(
            workbook_arguments(&command(), &matches),
            [PathBuf::from("a.twb"), PathBuf::from("b.twbx")]
        );
        for line in [
            &["rayfin-migrate", "sources"][..],
            &["rayfin-migrate", "calc", "parse", "SUM([a])"],
            &["rayfin-migrate", "licences"],
            &["rayfin-migrate", "repair", "list", "run"],
            // A hidden command is a child process of the tool and keeps its own contract.
            &[
                "rayfin-migrate",
                "fleet",
                "organize-profile",
                "book.twbx",
                "--out",
                "profile.json",
            ],
        ] {
            let matches = command().try_get_matches_from(line).unwrap();
            assert_eq!(
                workbook_arguments(&command(), &matches),
                Vec::<PathBuf>::new(),
                "{line:?}"
            );
        }
    }

    /// The path, in a command and its subcommands at any depth, of an argument that
    /// [`workbook_arguments`] would take for a workbook; `None` when there is none.
    fn workbook_argument_under(command: &clap::Command) -> Option<String> {
        let own = command
            .get_arguments()
            .find(|argument| matches!(argument.get_id().as_str(), "workbook" | "workbooks"))
            .map(|argument| format!("{} <{}>", command.get_name(), argument.get_id()));
        own.or_else(|| {
            command
                .get_subcommands()
                .filter(|sub_command| !sub_command.is_hide_set())
                .find_map(workbook_argument_under)
                .map(|below| format!("{} {below}", command.get_name()))
        })
    }

    #[test]
    fn no_command_under_another_sources_name_takes_a_workbook() {
        // The commands under a source's name read that source's files. An argument called
        // `workbook` there would be checked as a Tableau workbook before the command runs, and
        // the source's own file refused. Whatever the list and the commands hold.
        let command = crate::Cli::command();
        for declared in source::sources() {
            if declared.id == READ_AT_THE_TOP_LEVEL {
                continue;
            }
            let found = command
                .find_subcommand(&declared.id)
                .and_then(workbook_argument_under);
            assert_eq!(
                found, None,
                "`rayfin-migrate {}` is the name of a source and takes an argument called \
                 `workbook`: name the argument for what the source's file is, or, if the \
                 command is not that source's, give the source another name",
                declared.id
            );
        }
        // The top-level commands do take one: the lookup finds it where it is.
        assert_eq!(
            command
                .find_subcommand("inspect")
                .and_then(workbook_argument_under),
            Some("inspect <workbook>".to_owned())
        );
        let below = command
            .find_subcommand("migrate")
            .and_then(workbook_argument_under);
        assert!(below.is_some_and(|path| path.starts_with("migrate ")));
        assert_eq!(
            command
                .find_subcommand("sources")
                .and_then(workbook_argument_under),
            None
        );
    }

    #[test]
    fn an_argument_called_workbook_is_found_at_any_depth() {
        let file = |name: &'static str| clap::Arg::new(name);
        let made_up = clap::Command::new("ledger")
            .subcommand(clap::Command::new("list").arg(file("folder")))
            .subcommand(
                clap::Command::new("export")
                    .subcommand(clap::Command::new("all").arg(file("workbooks"))),
            );
        assert_eq!(
            workbook_argument_under(&made_up),
            Some("ledger export all <workbooks>".to_owned())
        );
        let named_for_its_file = clap::Command::new("ledger")
            .subcommand(clap::Command::new("inventory").arg(file("file")));
        assert_eq!(workbook_argument_under(&named_for_its_file), None);
        // A hidden command is the tool's own child process and is not looked into, as
        // `workbook_arguments` does not look into one.
        let hidden = clap::Command::new("ledger")
            .subcommand(clap::Command::new("child").hide(true).arg(file("workbook")));
        assert_eq!(workbook_argument_under(&hidden), None);
    }

    #[test]
    fn a_path_that_is_not_a_readable_file_is_left_to_the_command() {
        let dir = tempfile::tempdir().unwrap();
        // A directory, even one named like a file of another source, and a missing file.
        let folder = dir.path().join("report.pbix");
        std::fs::create_dir(&folder).unwrap();
        assert!(admit(&folder).is_ok());
        assert_eq!(unknown_note(&folder), None);
        let missing = dir.path().join("missing.accdb");
        assert!(admit(&missing).is_ok());
        assert_eq!(unknown_note(&missing), None);
        assert!(admit(Path::new("")).is_ok());
    }

    #[test]
    fn the_root_elements_name_is_the_one_a_parser_gives() {
        for xml in [
            "<workbook/>",
            "<document/>",
            "<document></document>",
            "<notes a='1' b=\"2\">text<a/></notes>",
            "<notes\n\ta='1'\n/>",
            "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<workbook version='18.1'><a/></workbook>",
            "<?xml version='1.0'?><!-- <workbook> --><?pi <workbook/> ?>\r\n \t<report/>",
            "<!----><!-- a - b --><a/>",
            "<x:workbook xmlns:x='urn:x'/>",
            "<x:report xmlns:x='urn:x'><workbook/></x:report>",
            "<_a.b-c/>",
            "<donn\u{e9}es/>",
        ] {
            let parsed = roxmltree::Document::parse(xml).unwrap_or_else(|e| panic!("{xml}: {e}"));
            assert_eq!(
                root_element_name(xml),
                Some(parsed.root_element().tag_name().name()),
                "{xml}"
            );
        }
        assert_eq!(root_element_name("\u{FEFF}<a/>"), Some("a"));
    }

    #[test]
    fn nothing_past_the_roots_start_tag_is_read() {
        // What follows the tag is not looked at: it may be anything.
        for (xml, name) in [
            ("<notes> <<< this is not XML", "notes"),
            ("<notes a='1'", "notes"),
            ("<notes/><second-root/>", "notes"),
            ("<notes>&undefined;</notes>", "notes"),
            ("<workbook><unclosed>", "workbook"),
            ("<?xml version='1.0'?><!-- c --><notes><a></b>", "notes"),
        ] {
            assert!(roxmltree::Document::parse(xml).is_err(), "{xml}");
            assert_eq!(root_element_name(xml), Some(name), "{xml}");
        }
        // Nor does it matter how much follows.
        let long = format!("<notes>{}", "<a/>".repeat(1_000_000));
        assert_eq!(root_element_name(&long), Some("notes"));
    }

    #[test]
    fn a_root_that_cannot_be_told_from_the_documents_start_is_none() {
        for xml in [
            "",
            " \r\n\t",
            "plain text",
            "text <a/>",
            "<",
            "<>",
            "< a/>",
            "</a>",
            "<a",
            "<1a/>",
            "<a&b/>",
            "<a=b/>",
            // A document type declaration, which the reader refuses, and markup that only
            // belongs inside an element.
            "<!DOCTYPE html><html/>",
            "<!DOCTYPE a [<!ENTITY e 'x'>]><a/>",
            "<![CDATA[<a/>]]>",
            // A comment or an instruction that never ends.
            "<!-- <a/>",
            "<?pi <a/>",
        ] {
            assert_eq!(root_element_name(xml), None, "{xml:?}");
        }
    }

    #[test]
    fn a_file_is_no_workbook_by_its_root_whatever_follows_it() {
        let dir = tempfile::tempdir().unwrap();
        let file = |name: &str, contents: &str| {
            let path = dir.path().join(name);
            std::fs::write(&path, contents).unwrap();
            path
        };
        // Not a workbook: the root says so, well formed or not, short or long.
        for contents in [
            "<document/>".to_owned(),
            "<document><a></b></document>".to_owned(),
            format!("<document>{}", "<a/>".repeat(100_000)),
        ] {
            let path = file(&format!("page.{UNCLAIMED}"), &contents);
            assert!(
                is_no_workbook(&path),
                "{}",
                &contents[..20.min(contents.len())]
            );
            assert!(unknown_note(&path).is_some());
        }
        // A workbook, damaged or not, and a document whose root cannot be told.
        for contents in [
            "<workbook/>",
            "<workbook><a></b></workbook>",
            "<workbook",
            "<!DOCTYPE html><html/>",
        ] {
            let path = file(&format!("page.{UNCLAIMED}"), contents);
            assert!(!is_no_workbook(&path), "{contents}");
            assert_eq!(unknown_note(&path), None, "{contents}");
        }
    }
}
