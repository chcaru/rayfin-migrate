//! The pins of the corpus samples' oracle files: `corpus/captures.lock.toml`.
//!
//! The samples' oracle captures (`<id>.json`) and Tableau's rendered views of them
//! (`<id>.evidence.json`) are not committed: they hold the samples' data, they are large, and
//! taking one needs a browser and the network. What is committed is their identity: one pin per
//! sample and kind, with the file's SHA-256, when and with which browser it was taken, and why it
//! is the one pinned. The tests (`rfm_testkit::corpus::capture`) and `fleet run` refuse a sample's
//! file that is not the pinned one, so that changing a sample's capture is a commit with a diff
//! and a reason, and no two machines compare against different captures without knowing it.
//!
//! The pins are written by `cargo xtask corpus capture --pin` and `cargo xtask corpus pin`.
//! Reading the TOML is left to the caller (this crate has no TOML parser): parse into
//! [`CaptureLock`], then call [`CaptureLock::validate`].

use std::collections::BTreeSet;
use std::fmt::Write as _;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// The file name of the lock, in `corpus/`.
pub const CAPTURE_LOCK_FILE: &str = "captures.lock.toml";

/// The pins of the samples' oracle files, sorted by id, then kind.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CaptureLock {
    /// The pins.
    #[serde(rename = "pin", default)]
    pub pins: Vec<CapturePin>,
}

/// Which oracle file of a sample a pin is for.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "camelCase")]
pub enum PinKind {
    /// The data capture (`oracle capture`), `<id>.json`.
    Capture,
    /// Tableau's rendered view (`oracle evidence`), `<id>.evidence.json`. Its screenshots are
    /// pinned through it: it records each one's SHA-256.
    Evidence,
}

impl PinKind {
    /// Both kinds, in order.
    pub const ALL: [Self; 2] = [Self::Capture, Self::Evidence];

    /// The kind as the lock writes it.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Capture => "capture",
            Self::Evidence => "evidence",
        }
    }

    /// The file name of a sample's file of this kind.
    #[must_use]
    pub fn file_name(self, id: &str) -> String {
        match self {
            Self::Capture => format!("{id}.json"),
            Self::Evidence => format!("{id}.evidence.json"),
        }
    }
}

/// The pinned identity of one oracle file of one sample.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CapturePin {
    /// The sample's corpus id.
    pub id: String,
    /// Which file.
    pub kind: PinKind,
    /// Its file name, [`PinKind::file_name`]: looked up under the captures directory.
    pub file: String,
    /// SHA-256 of the file's bytes, lowercase hexadecimal.
    pub sha256: String,
    /// When it was taken, as its provenance records it (RFC 3339).
    pub captured_at: String,
    /// The browser that took it, name and version.
    pub browser: String,
    /// Why this file is the one pinned: the reason of the latest change.
    pub reason: String,
}

/// How a run's oracle file compares with a sample's pin.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum PinStatus {
    /// The file is the pinned one.
    Pinned,
    /// The file is not the pinned one: a comparison with it is not the project's.
    Differs,
    /// The run had no such file.
    Absent,
    /// The lock pins no file of this kind for the sample.
    NotPinned,
}

/// How a run of a corpus sample stands to the sample's pins: whether its comparisons are the
/// project's.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SamplePins {
    /// The sample's corpus id.
    pub id: String,
    /// The data capture the run was given, against its pin.
    pub capture: PinStatus,
    /// The rendered view the run was given, against its pin.
    pub evidence: PinStatus,
    /// Whether the run was told to go on with files that are not the pinned ones
    /// (`--capture-override`): its comparisons are then not the project's.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub overridden: bool,
}

impl SamplePins {
    /// Whether both files are the pinned ones.
    #[must_use]
    pub fn all_pinned(&self) -> bool {
        self.capture == PinStatus::Pinned && self.evidence == PinStatus::Pinned
    }
}

impl PinStatus {
    /// Compares a file's SHA-256 (`None` when there is no file) with a pin.
    #[must_use]
    pub fn of(pin: Option<&CapturePin>, sha256: Option<&str>) -> Self {
        match (pin, sha256) {
            (_, None) => Self::Absent,
            (None, Some(_)) => Self::NotPinned,
            (Some(pin), Some(sha)) if pin.sha256 == sha => Self::Pinned,
            (Some(_), Some(_)) => Self::Differs,
        }
    }
}

/// A lock that breaks a rule of the format.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum PinError {
    /// The content violates a rule of the format.
    #[error("{0}")]
    Invalid(String),
}

impl CaptureLock {
    /// Checks every pin and sorts them by id, then kind.
    ///
    /// # Errors
    ///
    /// When an id is malformed, a pin is repeated, a file name is not the kind's for the id, a
    /// hash is not 64 lowercase hexadecimal digits, or a text field is empty or spans lines.
    pub fn validate(&mut self) -> Result<(), PinError> {
        let mut seen = BTreeSet::new();
        for pin in &self.pins {
            let invalid = |what: String| {
                Err(PinError::Invalid(format!(
                    "pin `{}` ({}): {what}",
                    pin.id,
                    pin.kind.as_str()
                )))
            };
            let mut bytes = pin.id.bytes();
            let id_ok = bytes
                .next()
                .is_some_and(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
                && bytes.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
            if !id_ok {
                return invalid("the id must match [a-z0-9][a-z0-9-]*".to_owned());
            }
            if !seen.insert((pin.id.as_str(), pin.kind)) {
                return invalid("appears more than once".to_owned());
            }
            if pin.file != pin.kind.file_name(&pin.id) {
                return invalid(format!("file must be `{}`", pin.kind.file_name(&pin.id)));
            }
            if pin.sha256.len() != 64
                || !pin
                    .sha256
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            {
                return invalid("sha256 must be 64 lowercase hexadecimal digits".to_owned());
            }
            for (field, value) in [
                ("captured_at", &pin.captured_at),
                ("browser", &pin.browser),
                ("reason", &pin.reason),
            ] {
                if value.trim().is_empty() || value.contains(['\n', '\r']) {
                    return invalid(format!("{field} must be one line of text"));
                }
            }
        }
        self.pins
            .sort_by(|a, b| (&a.id, a.kind).cmp(&(&b.id, b.kind)));
        Ok(())
    }

    /// The pin of a sample's file of a kind.
    #[must_use]
    pub fn get(&self, id: &str, kind: PinKind) -> Option<&CapturePin> {
        self.pins
            .iter()
            .find(|pin| pin.id == id && pin.kind == kind)
    }

    /// Pins a file, replacing any earlier pin of the same sample and kind.
    pub fn set(&mut self, pin: CapturePin) {
        match self
            .pins
            .binary_search_by(|p| (p.id.as_str(), p.kind).cmp(&(pin.id.as_str(), pin.kind)))
        {
            Ok(i) => self.pins[i] = pin,
            Err(i) => self.pins.insert(i, pin),
        }
    }

    /// The lock file text: deterministic, sorted by id and kind, with a header comment.
    #[must_use]
    pub fn to_toml(&self) -> String {
        let mut text = String::from(
            "# Generated by `cargo xtask corpus capture --pin` and `cargo xtask corpus pin`; do not\n\
             # edit by hand. The identity of each sample's oracle files (corpus/README.md, \"The\n\
             # captures\"): the tests and `fleet run` refuse a file whose SHA-256 is not the one\n\
             # pinned here. A change is a commit that says why, with both hashes.\n",
        );
        let mut pins: Vec<_> = self.pins.iter().collect();
        pins.sort_by(|a, b| (&a.id, a.kind).cmp(&(&b.id, b.kind)));
        for pin in pins {
            let _ = write!(
                text,
                "\n[[pin]]\nid = {}\nkind = {}\nfile = {}\nsha256 = {}\ncaptured_at = {}\n\
                 browser = {}\nreason = {}\n",
                toml_string(&pin.id),
                toml_string(pin.kind.as_str()),
                toml_string(&pin.file),
                toml_string(&pin.sha256),
                toml_string(&pin.captured_at),
                toml_string(&pin.browser),
                toml_string(&pin.reason),
            );
        }
        text
    }
}

/// A TOML basic string.
fn toml_string(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for c in value.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => {
                let _ = write!(out, "\\u{:04X}", u32::from(c));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pin(id: &str, kind: PinKind, sha: char) -> CapturePin {
        CapturePin {
            id: id.to_owned(),
            kind,
            file: kind.file_name(id),
            sha256: sha.to_string().repeat(64),
            captured_at: "2026-01-15T12:00:00Z".to_owned(),
            browser: "Edge 1.0".to_owned(),
            reason: "a \"quoted\" reason".to_owned(),
        }
    }

    #[test]
    fn validate_sorts_and_refuses_a_repeated_pin_or_a_wrong_file_name() {
        let mut lock = CaptureLock {
            pins: vec![
                pin("b", PinKind::Evidence, 'a'),
                pin("b", PinKind::Capture, 'b'),
                pin("a", PinKind::Capture, 'c'),
            ],
        };
        lock.validate().unwrap();
        let order: Vec<_> = lock.pins.iter().map(|p| (p.id.as_str(), p.kind)).collect();
        assert_eq!(
            order,
            [
                ("a", PinKind::Capture),
                ("b", PinKind::Capture),
                ("b", PinKind::Evidence)
            ]
        );
        lock.pins.push(pin("a", PinKind::Capture, 'd'));
        assert!(lock.validate().is_err());
        let mut wrong = CaptureLock {
            pins: vec![CapturePin {
                file: "a.json".to_owned(),
                ..pin("a", PinKind::Evidence, 'e')
            }],
        };
        assert!(wrong.validate().is_err());
    }

    #[test]
    fn set_replaces_the_pin_of_the_same_sample_and_kind() {
        let mut lock = CaptureLock::default();
        lock.set(pin("a", PinKind::Capture, 'a'));
        lock.set(pin("a", PinKind::Evidence, 'b'));
        lock.set(pin("a", PinKind::Capture, 'c'));
        assert_eq!(lock.pins.len(), 2);
        assert_eq!(
            lock.get("a", PinKind::Capture).unwrap().sha256,
            "c".repeat(64)
        );
    }

    #[test]
    fn status_compares_the_hash_with_the_pin() {
        let p = pin("a", PinKind::Capture, 'a');
        let same = "a".repeat(64);
        let other = "b".repeat(64);
        assert_eq!(PinStatus::of(Some(&p), Some(&same)), PinStatus::Pinned);
        assert_eq!(PinStatus::of(Some(&p), Some(&other)), PinStatus::Differs);
        assert_eq!(PinStatus::of(Some(&p), None), PinStatus::Absent);
        assert_eq!(PinStatus::of(None, Some(&same)), PinStatus::NotPinned);
    }

    #[test]
    fn the_text_escapes_quotes() {
        let lock = CaptureLock {
            pins: vec![pin("a", PinKind::Capture, 'a')],
        };
        assert!(
            lock.to_toml()
                .contains("reason = \"a \\\"quoted\\\" reason\"\n")
        );
    }
}
