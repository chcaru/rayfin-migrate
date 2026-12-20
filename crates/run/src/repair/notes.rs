//! Where the component library draws each kind of difference (`notes.toml`): the component, the
//! option that governs it, Tableau's rule, and whether a fix belongs in the app or is a gap of the
//! library. A brief quotes the note of its item's kind, or says that there is none yet.

use std::sync::OnceLock;

use serde::{Deserialize, Serialize};

/// Where a fix for a kind of difference belongs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Fix {
    /// The option is enough to match Tableau from the app.
    App,
    /// The library cannot draw it yet: report the gap rather than work round it in the app.
    Library,
    /// The rule says which case is which.
    Either,
}

impl Fix {
    /// What a brief says about it.
    #[must_use]
    pub const fn advice(self) -> &'static str {
        match self {
            Self::App => "fix it in the app, with the option above",
            Self::Library => {
                "the library cannot draw this yet: report it as a library gap (see the \
                 instruction), and do not work round it in the app"
            }
            Self::Either => {
                "fix it in the app when the option is set wrong; when the option is right and the \
                 library draws it otherwise, report a library gap"
            }
        }
    }
}

/// One entry of `notes.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Note {
    /// The gate (`g4c`, `g4b`).
    pub gate: String,
    /// The check: G4c's check, or G4b's issue kind.
    pub check: String,
    /// G4c's kind of difference.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// The library's component, as the app names it.
    pub component: String,
    /// Where it is, relative to the repository.
    pub file: String,
    /// The exported prop or option that governs it.
    pub option: String,
    /// What Tableau does that the app must match.
    pub rule: String,
    /// Where a fix belongs.
    pub fix: Fix,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NotesFile {
    note: Vec<Note>,
}

const NOTES: &str = include_str!("notes.toml");

/// Every note, as `notes.toml` lists them: none when it does not parse, which a test rules out.
#[must_use]
pub fn notes() -> &'static [Note] {
    static PARSED: OnceLock<Vec<Note>> = OnceLock::new();
    PARSED.get_or_init(|| {
        toml::from_str::<NotesFile>(NOTES)
            .map(|f| f.note)
            .unwrap_or_default()
    })
}

/// The note for a kind of difference.
#[must_use]
pub fn note(gate: &str, check: &str, kind: Option<&str>) -> Option<&'static Note> {
    notes()
        .iter()
        .find(|n| n.gate == gate && n.check == check && n.kind.as_deref() == kind)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_notes_parse_are_sorted_and_name_files_that_exist() {
        toml::from_str::<NotesFile>(NOTES).expect("notes.toml parses");
        let notes = notes();
        assert!(!notes.is_empty());
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let keys: Vec<(&str, &str, Option<&str>)> = notes
            .iter()
            .map(|n| (n.gate.as_str(), n.check.as_str(), n.kind.as_deref()))
            .collect();
        let mut sorted = keys.clone();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(
            keys, sorted,
            "notes.toml is sorted by gate, check and kind, each once"
        );
        for n in notes {
            assert!(
                matches!(n.gate.as_str(), "g4b" | "g4c"),
                "{}: notes are for g4b and g4c",
                n.check
            );
            assert!(root.join(&n.file).is_file(), "{} does not exist", n.file);
            for text in [&n.component, &n.option, &n.rule] {
                assert!(!text.trim().is_empty(), "{}: an empty field", n.check);
            }
        }
        assert_eq!(
            note("g4c", "guideColours", Some("guideColour")).map(|n| n.fix),
            Some(Fix::Either)
        );
        assert_eq!(note("g4c", "guideColours", None), None);
    }
}
