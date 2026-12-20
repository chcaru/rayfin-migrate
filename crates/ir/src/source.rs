//! The sources the tool knows, and the recognition of a file as one of them.
//!
//! A *source* is a kind of file or artifact the tool reads and migrates to a Fabric app
//! (`docs/sources/README.md`). Each source is declared once, in [`sources`]: its name, how far it
//! has come, how its files are recognised, the areas of its diagnostic codes, and its page. The
//! README's table of sources, `rayfin-migrate sources` and the message a command prints for a
//! file it does not read all come from that one list.
//!
//! [`recognize`] names the source of a file from its name and its first bytes. It looks at no
//! more than [`HEAD_BYTES`] bytes and cannot panic, whatever it is given: inputs are untrusted.

use std::borrow::Cow;
use std::fmt;
use std::sync::LazyLock;

use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::{Deserialize, Serialize};

/// The most leading bytes of a file that [`recognize`] looks at. A caller reads at most this
/// many bytes of a file before asking, and no [`LeadingBytes`] may be longer.
pub const HEAD_BYTES: usize = 64;

const LEADING_BYTES_PATTERN: &str = "^([0-9a-f]{2})+$";

/// How far a source has come (`docs/sources/README.md`, "Status words").
///
/// Variants are ordered from the least to the most advanced.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum SourceStatus {
    /// Put forward, in an issue or in a proposal page under review. Nothing is built.
    Proposed,
    /// Its proposal page is in the tree, with its stages. Nothing is built.
    Planned,
    /// Code for it has landed, and it does not yet meet the conditions for "supported".
    InProgress,
    /// It has a census, a value gate against the source's own output and the gates on what the
    /// app shows and does, and its numbers are published.
    Supported,
}

impl SourceStatus {
    /// The status as the documents write it: `proposed`, `planned`, `in progress`, `supported`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Proposed => "proposed",
            Self::Planned => "planned",
            Self::InProgress => "in progress",
            Self::Supported => "supported",
        }
    }

    /// Whether code for the source has landed: it is in progress or supported.
    #[must_use]
    pub const fn has_code(self) -> bool {
        matches!(self, Self::InProgress | Self::Supported)
    }
}

impl fmt::Display for SourceStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Bytes that only one source's files start with, such as the header of a database file.
///
/// A format whose container is shared with other formats (a zip archive, an XML or a JSON
/// document) has none: its first bytes do not say which format it is.
///
/// In JSON it is a string of lowercase hexadecimal digits, two per byte:
///
/// ```
/// use rfm_ir::source::LeadingBytes;
///
/// let magic = LeadingBytes::new(b"\x00\x01ab");
/// assert_eq!(serde_json::to_value(&magic).unwrap(), "00016162");
/// assert!(magic.starts(b"\x00\x01abc"));
/// assert!(!magic.starts(b"\x00\x01a"));
/// ```
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct LeadingBytes(Vec<u8>);

impl LeadingBytes {
    /// Creates leading bytes from the bytes themselves.
    #[must_use]
    pub fn new(bytes: &[u8]) -> Self {
        Self(bytes.to_vec())
    }

    /// The bytes.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }

    /// Whether `head`, the beginning of a file, starts with these bytes. Empty leading bytes
    /// start nothing.
    #[must_use]
    pub fn starts(&self, head: &[u8]) -> bool {
        !self.0.is_empty() && head.starts_with(&self.0)
    }
}

impl TryFrom<String> for LeadingBytes {
    type Error = LeadingBytesError;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        let digits = text.as_bytes();
        if digits.is_empty() || !digits.len().is_multiple_of(2) {
            return Err(LeadingBytesError { text });
        }
        let mut bytes = Vec::with_capacity(digits.len() / 2);
        for pair in digits.chunks_exact(2) {
            match (hex_value(pair[0]), hex_value(pair[1])) {
                (Some(high), Some(low)) => bytes.push(high << 4 | low),
                _ => return Err(LeadingBytesError { text }),
            }
        }
        Ok(Self(bytes))
    }
}

impl From<LeadingBytes> for String {
    fn from(bytes: LeadingBytes) -> Self {
        const DIGITS: &[u8; 16] = b"0123456789abcdef";
        let mut text = Self::with_capacity(bytes.0.len() * 2);
        for byte in bytes.0 {
            text.push(char::from(DIGITS[usize::from(byte >> 4)]));
            text.push(char::from(DIGITS[usize::from(byte & 0x0F)]));
        }
        text
    }
}

impl JsonSchema for LeadingBytes {
    fn schema_name() -> Cow<'static, str> {
        "LeadingBytes".into()
    }

    fn json_schema(_generator: &mut SchemaGenerator) -> Schema {
        json_schema!({
            "type": "string",
            "description": "Bytes that only one source's files start with, as lowercase \
                hexadecimal digits, two per byte.",
            "pattern": LEADING_BYTES_PATTERN,
        })
    }
}

/// The value of a lowercase hexadecimal digit.
const fn hex_value(digit: u8) -> Option<u8> {
    match digit {
        b'0'..=b'9' => Some(digit - b'0'),
        b'a'..=b'f' => Some(digit - b'a' + 10),
        _ => None,
    }
}

/// A string that is not valid [`LeadingBytes`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("invalid leading bytes {text:?}: expected lowercase hexadecimal digits, two per byte")]
pub struct LeadingBytesError {
    /// The rejected string.
    pub text: String,
}

/// One source, as it declares itself.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Source {
    /// The source's short name: lowercase letters, digits and hyphens, starting with a letter.
    /// It names the source's page (`docs/sources/<id>.md`), its crate (`crates/<id>`, package
    /// `rfm-<id>`) and, while the source is in progress, its commands (`rayfin-migrate <id>
    /// ...`).
    pub id: String,
    /// What its files are called, in the plural, as the README's table of sources has it:
    /// `Tableau workbooks`.
    pub name: String,
    /// How far it has come.
    pub status: SourceStatus,
    /// The extensions of its files: lowercase, without the dot, sorted.
    pub extensions: Vec<String>,
    /// Bytes that only its files start with. Empty when its files share their container with
    /// other formats; they are then recognised by extension alone.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub leading_bytes: Vec<LeadingBytes>,
    /// The areas of the diagnostic codes its front end reports (the letters of a
    /// [`DiagnosticCode`](crate::DiagnosticCode)), sorted. No two sources share an area. Empty
    /// until the source has code.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub diagnostic_areas: Vec<String>,
    /// Its page, as a path from the repository's root, with `/`.
    pub page: String,
}

impl Source {
    /// The extensions as a person writes them: `.twb, .twbx`.
    #[must_use]
    pub fn dotted_extensions(&self) -> String {
        let dotted: Vec<String> = self.extensions.iter().map(|e| format!(".{e}")).collect();
        dotted.join(", ")
    }
}

/// What `rayfin-migrate sources` prints.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SourceList {
    /// Every source the tool knows, the first source first.
    pub sources: Vec<Source>,
}

impl SourceList {
    /// The list of this build: [`sources`].
    #[must_use]
    pub fn current() -> Self {
        Self {
            sources: sources().to_vec(),
        }
    }
}

/// Every source the tool knows, the first source first.
///
/// This is the one place where a source is declared. Adding a source, or moving one to its next
/// status, is a change to this list, to the two tables that show it (the README's and the
/// roadmap's "Sources") and to nothing else; tests hold the three together.
#[must_use]
pub fn sources() -> &'static [Source] {
    &REGISTRY
}

/// The source with the given [`Source::id`].
#[must_use]
pub fn source(id: &str) -> Option<&'static Source> {
    sources().iter().find(|source| source.id == id)
}

static REGISTRY: LazyLock<Vec<Source>> = LazyLock::new(|| {
    vec![
        // A packaged workbook is a zip archive and a plain one is XML: both containers are
        // shared with other formats, so there are no leading bytes, and the reader
        // (`rfm-tableau`) decides from the content. Its areas are those of the whole front end,
        // which only this source has.
        declare(
            "tableau",
            "Tableau workbooks",
            SourceStatus::Supported,
            &["twb", "twbx"],
            &[],
            &["ASM", "CALC", "LAY", "ORC", "PLN", "RES", "TWB", "VIS"],
            "docs/sources/tableau.md",
        ),
        // The project file, the report's definition file, the template and the single-file
        // report. The first two are JSON, the others zip archives.
        declare(
            "power-bi",
            "Power BI reports",
            SourceStatus::InProgress,
            &["pbip", "pbir", "pbit", "pbix"],
            &[],
            &["PBI"],
            "docs/sources/power-bi.md",
        ),
        // Both database formats start with the same four bytes and the engine's name. A
        // template package (`.accdt`), which is what the reader (`rfm-access`) opens, is a zip
        // archive and is recognised by its extension.
        declare(
            "access",
            "Access databases",
            SourceStatus::InProgress,
            &["accdb", "accdt", "mdb"],
            &[
                b"\x00\x01\x00\x00Standard ACE DB\x00",
                b"\x00\x01\x00\x00Standard Jet DB\x00",
            ],
            &["ACC"],
            "docs/sources/access.md",
        ),
    ]
});

fn declare(
    id: &str,
    name: &str,
    status: SourceStatus,
    extensions: &[&str],
    leading_bytes: &[&[u8]],
    diagnostic_areas: &[&str],
    page: &str,
) -> Source {
    let owned = |items: &[&str]| items.iter().map(|&item| item.to_owned()).collect();
    Source {
        id: id.to_owned(),
        name: name.to_owned(),
        status,
        extensions: owned(extensions),
        leading_bytes: leading_bytes
            .iter()
            .map(|bytes| LeadingBytes::new(bytes))
            .collect(),
        diagnostic_areas: owned(diagnostic_areas),
        page: page.to_owned(),
    }
}

/// What told [`recognize`] which source a file is of.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RecognizedBy {
    /// The file starts with bytes that only that source's files start with.
    LeadingBytes,
    /// The file's name ends in one of that source's extensions. The content was not decisive,
    /// so the file may still be something else under that name.
    Extension,
}

/// A file recognised as a source's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Recognition<'a> {
    /// The source.
    pub source: &'a Source,
    /// What told.
    pub by: RecognizedBy,
}

/// Names the source of a file among [`sources`], from its name and its first bytes, or `None`
/// when no source claims it.
///
/// See [`recognize_among`] for the rule.
#[must_use]
pub fn recognize(file_name: &str, head: &[u8]) -> Option<Recognition<'static>> {
    recognize_among(sources(), file_name, head)
}

/// Names the source of a file among `sources`, from its name and its first bytes.
///
/// The content decides before the name: a file that starts with a source's [`LeadingBytes`] is
/// that source's, whatever it is called. Otherwise the extension of `file_name` decides (the
/// text after the last dot of its last path component, compared without regard to ASCII case; a
/// name that starts with its only dot has none). Otherwise no source claims the file.
///
/// `head` is the beginning of the file: at most [`HEAD_BYTES`] bytes of it are looked at, and
/// it may be shorter than the file or empty. Nothing here can panic.
#[must_use]
pub fn recognize_among<'a>(
    sources: &'a [Source],
    file_name: &str,
    head: &[u8],
) -> Option<Recognition<'a>> {
    let head = head.get(..HEAD_BYTES).unwrap_or(head);
    let by_content = sources.iter().find(|source| {
        source
            .leading_bytes
            .iter()
            .any(|leading| leading.starts(head))
    });
    if let Some(source) = by_content {
        return Some(Recognition {
            source,
            by: RecognizedBy::LeadingBytes,
        });
    }
    let extension = extension(file_name)?;
    sources
        .iter()
        .find(|source| {
            source
                .extensions
                .iter()
                .any(|known| known.eq_ignore_ascii_case(extension))
        })
        .map(|source| Recognition {
            source,
            by: RecognizedBy::Extension,
        })
}

/// The extension of a file name or path: the text after the last dot of its last component,
/// when both it and the text before the dot are not empty.
fn extension(file_name: &str) -> Option<&str> {
    let last = file_name.rsplit(['/', '\\']).next().unwrap_or(file_name);
    match last.rsplit_once('.') {
        Some((stem, extension)) if !stem.is_empty() && !extension.is_empty() => Some(extension),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    // The tests of recognition and of the JSON state what a made-up list holds, never what a
    // real source's entry holds: an entry of the real list changes as its source moves on, and
    // such a change must not need a test changed. What is asserted of the real list is true of
    // any list that follows the rules.

    /// The start of a file of the made-up `ledger` source in each of its two formats, which
    /// begin with the same four bytes, then bytes that mean nothing.
    const LEDGER: &[u8] = b"\x00\x01\x00\x00Ledger File Fmt\x00\x02\x00\x00\x00";
    const JOURNAL: &[u8] = b"\x00\x01\x00\x00Journal File F\x00\x01\x00\x00\x00";

    /// Three made-up sources, one in each way a source is recognised: by extension only, and by
    /// leading bytes as well.
    fn made_up() -> Vec<Source> {
        vec![
            declare(
                "sheets",
                "Sheet files",
                SourceStatus::Supported,
                &["shk", "sht", "shtx"],
                &[],
                &["SHA", "SHB"],
                "docs/sources/sheets.md",
            ),
            declare(
                "panels",
                "Panel reports",
                SourceStatus::Planned,
                &["pnl", "pnlx"],
                &[],
                &[],
                "docs/sources/panels.md",
            ),
            declare(
                "ledger",
                "Ledger files",
                SourceStatus::Proposed,
                &["ldb", "ldg"],
                &[&LEDGER[..20], &JOURNAL[..19]],
                &[],
                "docs/sources/README.md",
            ),
        ]
    }

    fn among<'a>(
        sources: &'a [Source],
        name: &str,
        head: &[u8],
    ) -> Option<(&'a str, RecognizedBy)> {
        recognize_among(sources, name, head).map(|r| (r.source.id.as_str(), r.by))
    }

    /// What is wrong with a list of sources, by the rules a declaration follows; empty when
    /// nothing is.
    fn problems(sources: &[Source]) -> Vec<String> {
        let mut problems = Vec::new();
        let mut ids = BTreeSet::new();
        let mut names = BTreeSet::new();
        let mut extensions = BTreeSet::new();
        let mut areas = BTreeSet::new();
        for source in sources {
            let id = &source.id;
            let id_ok = id.starts_with(|c: char| c.is_ascii_lowercase())
                && id
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
            if !id_ok {
                problems.push(format!("{id:?}: an id is [a-z][a-z0-9-]*"));
            }
            if !ids.insert(id.as_str()) {
                problems.push(format!("{id}: the id is declared twice"));
            }
            if source.name.trim().is_empty() || !names.insert(source.name.as_str()) {
                problems.push(format!("{id}: the name is empty or declared twice"));
            }
            if source.extensions.is_empty() && source.leading_bytes.is_empty() {
                problems.push(format!("{id}: nothing recognises its files"));
            }
            if !source.extensions.is_sorted() {
                problems.push(format!("{id}: the extensions are not sorted"));
            }
            for extension in &source.extensions {
                let ok = !extension.is_empty()
                    && extension
                        .chars()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit());
                if !ok {
                    problems.push(format!("{id}: extension {extension:?} is not [a-z0-9]+"));
                }
                if !extensions.insert(extension.as_str()) {
                    problems.push(format!("{id}: extension {extension:?} is declared twice"));
                }
            }
            for leading in &source.leading_bytes {
                let bytes = leading.as_bytes();
                if bytes.is_empty() || bytes.len() > HEAD_BYTES {
                    problems.push(format!(
                        "{id}: leading bytes are 1 to {HEAD_BYTES} bytes, not {}",
                        bytes.len()
                    ));
                }
                // One source's bytes at the start of another's would make the order of the list
                // decide which source a file is of.
                let ambiguous = sources.iter().filter(|other| other.id != *id).any(|other| {
                    other
                        .leading_bytes
                        .iter()
                        .any(|theirs| theirs.starts(bytes) || leading.starts(theirs.as_bytes()))
                });
                if ambiguous {
                    problems.push(format!("{id}: leading bytes overlap another source's"));
                }
            }
            if !source.diagnostic_areas.is_sorted() {
                problems.push(format!("{id}: the diagnostic areas are not sorted"));
            }
            for area in &source.diagnostic_areas {
                let ok =
                    matches!(area.len(), 3 | 4) && area.chars().all(|c| c.is_ascii_uppercase());
                if !ok {
                    problems.push(format!("{id}: area {area:?} is not 3-4 uppercase letters"));
                }
                if !areas.insert(area.as_str()) {
                    problems.push(format!("{id}: area {area:?} is declared twice"));
                }
            }
            let page = &source.page;
            let page_ok = page.ends_with(".md")
                && !page.starts_with('/')
                && !page.contains('\\')
                && !page.contains(':')
                && page.split('/').all(|part| !part.is_empty() && part != "..");
            if !page_ok {
                problems.push(format!("{id}: page {page:?} is not a path from the root"));
            }
        }
        problems
    }

    fn one(id: &str, extensions: &[&str], leading_bytes: &[&[u8]], areas: &[&str]) -> Source {
        declare(
            id,
            &format!("{id} files"),
            SourceStatus::Proposed,
            extensions,
            leading_bytes,
            areas,
            "docs/sources/README.md",
        )
    }

    #[test]
    fn the_declared_sources_follow_the_rules() {
        assert_eq!(problems(sources()), Vec::<String>::new());
    }

    #[test]
    fn the_made_up_sources_follow_the_rules_too() {
        assert_eq!(problems(&made_up()), Vec::<String>::new());
    }

    #[test]
    fn the_first_source_is_tableau_and_each_source_is_found_by_its_id() {
        assert_eq!(sources().first().map(|s| s.id.as_str()), Some("tableau"));
        for declared in sources() {
            assert_eq!(source(&declared.id), Some(declared));
            // An id is matched as it is written.
            assert_eq!(source(&declared.id.to_uppercase()), None, "{}", declared.id);
        }
        assert_eq!(source(""), None);
    }

    #[test]
    fn each_declared_source_claims_the_files_it_declares() {
        // Whatever the list holds: a file under one of a source's extensions, in either case,
        // and a file that starts with one of its leading bytes, whatever it is called, is that
        // source's.
        for declared in sources() {
            for extension in &declared.extensions {
                let upper = extension.to_uppercase();
                for name in [format!("file.{extension}"), format!("FILE.{upper}")] {
                    let recognition = recognize(&name, b"").unwrap_or_else(|| panic!("{name}"));
                    assert_eq!(recognition.source, declared, "{name}");
                    assert_eq!(recognition.by, RecognizedBy::Extension, "{name}");
                }
            }
            for leading in &declared.leading_bytes {
                let mut head = leading.as_bytes().to_vec();
                head.extend_from_slice(b"\x00 the rest of the file");
                for name in ["file", "file.no-source", ""] {
                    let recognition =
                        recognize(name, &head).unwrap_or_else(|| panic!("{}", declared.id));
                    assert_eq!(recognition.source, declared, "{name:?}");
                    assert_eq!(recognition.by, RecognizedBy::LeadingBytes, "{name:?}");
                }
            }
        }
    }
    #[test]
    fn each_rule_of_a_declaration_can_fail() {
        let bad_page = Source {
            page: "../outside.md".to_owned(),
            ..one("p", &["p"], &[], &[])
        };
        let cases: Vec<(Vec<Source>, &str)> = vec![
            (vec![one("Tableau", &["a"], &[], &[])], "an id is"),
            (vec![one("9a", &["a"], &[], &[])], "an id is"),
            (
                vec![one("a", &["a"], &[], &[]), one("a", &["b"], &[], &[])],
                "the id is declared twice",
            ),
            (vec![one("a", &[], &[], &[])], "nothing recognises"),
            (vec![one("a", &["b", "a"], &[], &[])], "not sorted"),
            (vec![one("a", &["Twb"], &[], &[])], "is not [a-z0-9]+"),
            (vec![one("a", &[".twb"], &[], &[])], "is not [a-z0-9]+"),
            (
                vec![one("a", &["x"], &[], &[]), one("b", &["x"], &[], &[])],
                "extension \"x\" is declared twice",
            ),
            (
                vec![one("a", &["a"], &[b""], &[])],
                "leading bytes are 1 to 64",
            ),
            (
                vec![one("a", &["a"], &[&[7; HEAD_BYTES + 1]], &[])],
                "leading bytes are 1 to 64",
            ),
            (
                vec![
                    one("a", &["a"], &[b"AB"], &[]),
                    one("b", &["b"], &[b"ABC"], &[]),
                ],
                "overlap",
            ),
            (
                vec![
                    one("a", &["a"], &[b"ABC"], &[]),
                    one("b", &["b"], &[b"AB"], &[]),
                ],
                "overlap",
            ),
            (
                vec![one("a", &["a"], &[], &["TWB", "PLN"])],
                "areas are not sorted",
            ),
            (
                vec![one("a", &["a"], &[], &["tw"])],
                "is not 3-4 uppercase letters",
            ),
            (
                vec![one("a", &["a"], &[], &["TWB12"])],
                "is not 3-4 uppercase letters",
            ),
            (
                vec![
                    one("a", &["a"], &[], &["LDG"]),
                    one("b", &["b"], &[], &["LDG"]),
                ],
                "area \"LDG\" is declared twice",
            ),
            (vec![bad_page], "is not a path from the root"),
        ];
        for (sources, expected) in cases {
            let found = problems(&sources);
            assert!(
                found.iter().any(|problem| problem.contains(expected)),
                "expected a problem with {expected:?}, found {found:?}"
            );
        }
        // One source may declare leading bytes of which one starts another.
        let nested = [one("a", &["a"], &[b"AB", b"ABC"], &[])];
        assert_eq!(problems(&nested), Vec::<String>::new());
    }

    #[test]
    fn a_file_is_recognised_by_its_extension_without_regard_to_case() {
        let sources = made_up();
        for (name, id) in [
            ("book.sht", "sheets"),
            ("Book.SHTX", "sheets"),
            ("report.pnl", "panels"),
            ("report.Pnlx", "panels"),
            ("orders.ldg", "ledger"),
            ("ORDERS.LDB", "ledger"),
            ("dir.with.dots/orders.ldb", "ledger"),
            (r"C:\some where\book.v2.shtx", "sheets"),
        ] {
            let by_name = Some((id, RecognizedBy::Extension));
            assert_eq!(among(&sources, name, b"anything"), by_name, "{name}");
        }
    }

    #[test]
    fn a_file_no_source_claims_is_not_recognised() {
        let sources = made_up();
        for name in [
            "",
            "book",
            "book.",
            ".sht",
            "dir.shtx/book",
            r"dir.shtx\book",
            "book.sht.bak",
            "book.shtx ",
            "data.zip",
            "sht",
            // Case is folded for ASCII only: the Kelvin sign is not a `k`.
            "book.sh\u{212a}",
        ] {
            assert_eq!(among(&sources, name, b"PK\x03\x04"), None, "{name:?}");
            assert_eq!(among(&sources, name, b""), None, "{name:?}");
        }
        assert_eq!(recognize_among(&[], "book.sht", LEDGER), None);
    }

    #[test]
    fn a_header_is_recognised_whatever_the_file_is_called() {
        let sources = made_up();
        for head in [LEDGER, JOURNAL] {
            for name in [
                "orders.ldg",
                "orders.ldb",
                "orders",
                "book.shtx",
                "report.pnl",
                "",
            ] {
                let by_content = Some(("ledger", RecognizedBy::LeadingBytes));
                assert_eq!(among(&sources, name, head), by_content, "{name}");
            }
        }
    }

    #[test]
    fn a_header_cut_short_or_altered_falls_back_to_the_name() {
        let sources = made_up();
        // Every proper prefix of the header, and the header with any one byte changed.
        let header = &LEDGER[..20];
        for length in 0..header.len() {
            assert_eq!(
                among(&sources, "orders", &header[..length]),
                None,
                "{length}"
            );
            let named = among(&sources, "orders.ldg", &header[..length]);
            assert_eq!(named, Some(("ledger", RecognizedBy::Extension)), "{length}");
        }
        for index in 0..header.len() {
            let mut altered = header.to_vec();
            altered[index] ^= 0x20;
            assert_eq!(among(&sources, "orders", &altered), None, "{index}");
        }
    }
    #[test]
    fn recognition_looks_at_no_more_than_the_head() {
        // Leading bytes longer than the head a caller reads can never match, even when the
        // caller hands over more.
        let long = [one("long", &["long"], &[&[7; HEAD_BYTES + 1]], &[])];
        assert_eq!(recognize_among(&long, "file", &[7; 4 * HEAD_BYTES]), None);
        let exact = [one("exact", &["exact"], &[&[7; HEAD_BYTES]], &[])];
        let by = recognize_among(&exact, "file", &[7; 4 * HEAD_BYTES]).map(|r| r.by);
        assert_eq!(by, Some(RecognizedBy::LeadingBytes));
    }

    #[test]
    fn recognition_never_panics_on_arbitrary_input() {
        // Every single byte as a head, alone and repeated; heads of every length up to twice the
        // limit; and names made of separators, dots and bytes that are not ASCII.
        let made_up = made_up();
        for byte in 0..=u8::MAX {
            let _ = recognize("file", &[byte]);
            let _ = recognize_among(&made_up, "file.ldg", &[byte; 3 * HEAD_BYTES]);
        }
        let pattern: Vec<u8> = (0..2 * HEAD_BYTES).map(|i| (i * 37 % 251) as u8).collect();
        for length in 0..=pattern.len() {
            let _ = recognize("file", &pattern[..length]);
            let _ = recognize_among(&made_up, "file.ldb", &pattern[..length]);
        }
        for name in [
            ".",
            "..",
            "...",
            "/",
            "\\",
            "a/",
            "a\\",
            "/.",
            "\\.",
            "./.",
            "a.b/.c",
            ".\u{0}.",
            "\u{1F600}.\u{1F600}",
            "é.É",
            "a.\u{130}",
            &"x.".repeat(10_000),
            &"/".repeat(10_000),
        ] {
            let _ = recognize(name, LEDGER);
            let _ = recognize(name, b"");
            let _ = recognize_among(&made_up, name, LEDGER);
        }
    }

    #[test]
    fn the_first_source_in_the_list_wins_an_extension_two_sources_share() {
        // The rules forbid it; recognition is still defined.
        let both = [one("a", &["x"], &[], &[]), one("b", &["x"], &[], &[])];
        let id = recognize_among(&both, "f.x", b"").map(|r| r.source.id.clone());
        assert_eq!(id.as_deref(), Some("a"));
    }

    #[test]
    fn a_source_serializes_with_camel_case_fields_and_reads_back() {
        let ledger = declare(
            "ledger",
            "Ledger files",
            SourceStatus::InProgress,
            &["ldb", "ldg"],
            &[b"\x00\xffLG", b"LJ\x00\x01"],
            &["LDA", "LDG"],
            "docs/sources/ledger.md",
        );
        let json = serde_json::to_value(&ledger).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "id": "ledger",
                "name": "Ledger files",
                "status": "inProgress",
                "extensions": ["ldb", "ldg"],
                "leadingBytes": ["00ff4c47", "4c4a0001"],
                "diagnosticAreas": ["LDA", "LDG"],
                "page": "docs/sources/ledger.md",
            })
        );
        assert_eq!(serde_json::from_value::<Source>(json).unwrap(), ledger);

        // A source with no leading bytes and no area yet writes neither key, and reads back.
        let bare = one("bare", &["b"], &[], &[]);
        let json = serde_json::to_value(&bare).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "id": "bare",
                "name": "bare files",
                "status": "proposed",
                "extensions": ["b"],
                "page": "docs/sources/README.md",
            })
        );
        assert_eq!(serde_json::from_value::<Source>(json).unwrap(), bare);
    }

    #[test]
    fn the_list_of_this_build_serializes_and_reads_back() {
        // Whatever it holds: as a document and entry by entry.
        let list = SourceList::current();
        assert_eq!(list.sources, sources());
        let text = serde_json::to_string(&list).unwrap();
        assert_eq!(serde_json::from_str::<SourceList>(&text).unwrap(), list);
        for declared in sources() {
            let json = serde_json::to_value(declared).unwrap();
            assert_eq!(json["id"], declared.id.as_str());
            assert_eq!(&serde_json::from_value::<Source>(json).unwrap(), declared);
        }
    }
    #[test]
    fn leading_bytes_are_validated_when_read() {
        for bad in ["", "0", "0g", "AB", "00 01", "0x00", "000"] {
            assert!(
                serde_json::from_value::<LeadingBytes>(serde_json::json!(bad)).is_err(),
                "{bad:?}"
            );
        }
        let read: LeadingBytes = serde_json::from_value(serde_json::json!("00ff7f")).unwrap();
        assert_eq!(read.as_bytes(), [0x00, 0xFF, 0x7F]);
        assert!(!LeadingBytes::new(b"").starts(b"anything"));
    }

    #[test]
    fn statuses_are_ordered_and_named_as_the_documents_name_them() {
        use SourceStatus::{InProgress, Planned, Proposed, Supported};
        assert!(Proposed < Planned && Planned < InProgress && InProgress < Supported);
        let words: Vec<String> = [Proposed, Planned, InProgress, Supported]
            .iter()
            .map(ToString::to_string)
            .collect();
        assert_eq!(words, ["proposed", "planned", "in progress", "supported"]);
        assert_eq!(serde_json::to_value(InProgress).unwrap(), "inProgress");
        assert!(!Proposed.has_code() && !Planned.has_code());
        assert!(InProgress.has_code() && Supported.has_code());
    }

    #[test]
    fn extensions_are_written_with_their_dots() {
        let sheets = one("sheets", &["sht", "shtx"], &[], &[]);
        assert_eq!(sheets.dotted_extensions(), ".sht, .shtx");
        assert_eq!(one("one", &["o"], &[], &[]).dotted_extensions(), ".o");
    }
}
