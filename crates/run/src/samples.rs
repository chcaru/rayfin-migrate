//! The corpus samples this binary was built with, and the pins of their oracle files.
//!
//! The binary carries `corpus/manifest.toml` and `corpus/captures.lock.toml` of its own source,
//! so that a capture is judged by the pins of the commit that judges with it: changing a sample's
//! capture is a commit, and a binary built before it refuses the new file as it refuses any other.
//! A run is of a sample when its view is the sample's published view, whatever manifest named it.

use std::path::{Path, PathBuf};

use rfm_ir::pins::{CaptureLock, PinKind, PinStatus, SamplePins};
use serde::Deserialize;

use crate::{Error, util};

/// The corpus manifest of this binary's source.
const CORPUS_MANIFEST: &str = include_str!("../../../corpus/manifest.toml");

/// The capture lock of this binary's source.
const CAPTURE_LOCK: &str = include_str!("../../../corpus/captures.lock.toml");

/// The directory of the samples' captures, `<id>.json`, as in the tests.
pub const CAPTURE_DIR_ENV: &str = "RFM_CAPTURE_DIR";

/// The directory of the samples' rendered views, `<id>.evidence.json`; the capture directory when
/// unset.
pub const EVIDENCE_DIR_ENV: &str = "RFM_EVIDENCE_DIR";

/// A corpus sample: its id and published view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sample {
    /// The corpus id.
    pub id: String,
    /// The published view (`source_page`).
    pub view_url: String,
}

#[derive(Deserialize)]
struct Corpus {
    #[serde(default)]
    workbook: Vec<CorpusEntry>,
}

#[derive(Deserialize)]
struct CorpusEntry {
    id: String,
    source_page: String,
}

/// The samples of this binary's corpus manifest.
///
/// # Errors
///
/// [`Error::Step`] when the embedded manifest is not valid, which its tests rule out.
pub fn samples() -> Result<Vec<Sample>, Error> {
    let corpus: Corpus = toml::from_str(CORPUS_MANIFEST)
        .map_err(|e| Error::Step(format!("the built-in corpus manifest: {e}")))?;
    Ok(corpus
        .workbook
        .into_iter()
        .map(|entry| Sample {
            id: entry.id,
            view_url: entry.source_page,
        })
        .collect())
}

/// The pins of this binary's capture lock.
///
/// # Errors
///
/// [`Error::Step`] when the embedded lock is not valid, which its tests rule out.
pub fn lock() -> Result<CaptureLock, Error> {
    let mut lock: CaptureLock = toml::from_str(CAPTURE_LOCK)
        .map_err(|e| Error::Step(format!("the built-in capture lock: {e}")))?;
    lock.validate()
        .map_err(|e| Error::Step(format!("the built-in capture lock: {e}")))?;
    Ok(lock)
}

/// A view address without what does not name the view: the query, the fragment and a trailing
/// `/`, in lowercase.
fn view_key(url: &str) -> String {
    let end = url.find(['?', '#']).unwrap_or(url.len());
    url[..end].trim_end_matches('/').to_ascii_lowercase()
}

/// The sample whose published view `view_url` is, if any.
///
/// # Errors
///
/// As [`samples`].
pub fn of_view(view_url: &str) -> Result<Option<Sample>, Error> {
    let key = view_key(view_url);
    Ok(samples()?
        .into_iter()
        .find(|sample| view_key(&sample.view_url) == key))
}

/// The sample of the given id, if any.
///
/// # Errors
///
/// As [`samples`].
pub fn by_id(id: &str) -> Result<Option<Sample>, Error> {
    Ok(samples()?.into_iter().find(|sample| sample.id == id))
}

/// Where a sample's capture is looked for: `<RFM_CAPTURE_DIR>/<id>.json`, else `fallback/<id>.json`.
#[must_use]
pub fn capture_path(id: &str, fallback: &Path) -> PathBuf {
    capture_dir(fallback).join(PinKind::Capture.file_name(id))
}

/// Where a sample's rendered view is looked for: `<RFM_EVIDENCE_DIR>/<id>.evidence.json`, else
/// beside its capture.
#[must_use]
pub fn evidence_path(id: &str, fallback: &Path) -> PathBuf {
    env_dir(EVIDENCE_DIR_ENV)
        .unwrap_or_else(|| capture_dir(fallback))
        .join(PinKind::Evidence.file_name(id))
}

fn capture_dir(fallback: &Path) -> PathBuf {
    env_dir(CAPTURE_DIR_ENV).unwrap_or_else(|| fallback.to_path_buf())
}

fn env_dir(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from)
}

/// The SHA-256 of a file, `None` when there is none or it cannot be read.
#[must_use]
pub fn file_sha256(path: Option<&Path>) -> Option<String> {
    path.and_then(|p| std::fs::read(p).ok())
        .map(|bytes| util::sha256(&bytes))
}

/// A sample's files against its pins.
#[must_use]
pub fn status(
    lock: &CaptureLock,
    id: &str,
    capture_sha256: Option<&str>,
    evidence_sha256: Option<&str>,
    overridden: bool,
) -> SamplePins {
    SamplePins {
        id: id.to_owned(),
        capture: PinStatus::of(lock.get(id, PinKind::Capture), capture_sha256),
        evidence: PinStatus::of(lock.get(id, PinKind::Evidence), evidence_sha256),
        overridden,
    }
}

/// What is wrong with a sample's files, one sentence per file that is not the pinned one, with the
/// kind of file it is about; empty when both are.
#[must_use]
pub fn problems(
    lock: &CaptureLock,
    pins: &SamplePins,
    capture: Option<&Path>,
    evidence: Option<&Path>,
) -> Vec<(PinKind, String)> {
    let mut problems = Vec::new();
    for (kind, status, path) in [
        (PinKind::Capture, pins.capture, capture),
        (PinKind::Evidence, pins.evidence, evidence),
    ] {
        let pinned = lock.get(&pins.id, kind).map_or_else(
            || "none is pinned".to_owned(),
            |pin| {
                format!(
                    "the pinned one has SHA-256 {} (taken {})",
                    pin.sha256, pin.captured_at
                )
            },
        );
        let at = path.map_or_else(String::new, |p| format!(" at {}", p.display()));
        let what = match status {
            PinStatus::Pinned => continue,
            PinStatus::Absent => format!("has no {}{at}", kind.as_str()),
            PinStatus::NotPinned => format!("has a {}{at}, but {pinned}", kind.as_str()),
            PinStatus::Differs => format!(
                "has a {}{at} with SHA-256 {}, but {pinned}",
                kind.as_str(),
                file_sha256(path).unwrap_or_default()
            ),
        };
        problems.push((kind, format!("sample {} {what}", pins.id)));
    }
    problems
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_built_in_corpus_and_lock_are_valid_and_pin_every_sample() {
        let samples = samples().unwrap();
        let lock = lock().unwrap();
        assert!(!samples.is_empty());
        for sample in &samples {
            for kind in PinKind::ALL {
                assert!(
                    lock.get(&sample.id, kind).is_some(),
                    "{} {kind:?}",
                    sample.id
                );
            }
        }
    }

    #[test]
    fn a_sample_is_found_by_its_view_whatever_the_query_slash_or_case() {
        let first = samples().unwrap().remove(0);
        let url = format!("{}/?:showVizHome=no#1", first.view_url.to_uppercase());
        assert_eq!(of_view(&url).unwrap(), Some(first.clone()));
        assert_eq!(by_id(&first.id).unwrap(), Some(first));
        assert_eq!(of_view("https://example.test/views/A/B").unwrap(), None);
    }

    #[test]
    fn files_are_judged_against_their_pins() {
        let lock = lock().unwrap();
        let sample = samples().unwrap().remove(0);
        let capture = lock
            .get(&sample.id, PinKind::Capture)
            .unwrap()
            .sha256
            .clone();
        let pins = status(&lock, &sample.id, Some(&capture), None, false);
        assert_eq!(pins.capture, PinStatus::Pinned);
        assert_eq!(pins.evidence, PinStatus::Absent);
        assert!(!pins.all_pinned());
        let found = problems(&lock, &pins, None, None);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].0, PinKind::Evidence);
        assert!(found[0].1.contains("has no evidence"), "{found:?}");

        let dir = tempfile::tempdir().unwrap();
        let other = dir.path().join("x.json");
        std::fs::write(&other, b"{}").unwrap();
        let sha = file_sha256(Some(&other));
        let pins = status(&lock, &sample.id, sha.as_deref(), sha.as_deref(), true);
        assert_eq!(
            (pins.capture, pins.evidence),
            (PinStatus::Differs, PinStatus::Differs)
        );
        let found = problems(&lock, &pins, Some(&other), Some(&other));
        assert_eq!(found.len(), 2);
        assert!(found[0].1.contains(&capture), "{found:?}");
        assert_eq!(
            status(&lock, "not-a-sample", sha.as_deref(), None, false).capture,
            PinStatus::NotPinned
        );
    }
}
