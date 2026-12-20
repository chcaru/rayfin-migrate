//! `cargo xtask corpus pin ...` and `corpus capture|evidence --pin`: write a sample's pin in
//! `corpus/captures.lock.toml`.
//!
//! A pin is the identity of one oracle file of one sample: its SHA-256, when and with which
//! browser it was taken (read from the file's provenance), and why it is the one pinned. The
//! tests and `fleet run` refuse a sample's file whose SHA-256 is not pinned, so changing a
//! sample's capture is this command, then a commit of the lock line with its reason.

use std::path::Path;

use anyhow::{Context as _, bail, ensure};
use rfm_ir::pins::{CaptureLock, CapturePin, PinKind};
use rfm_testkit::corpus;
use serde::Deserialize;

/// The part of a capture's or rendered view's JSON a pin reads.
#[derive(Deserialize)]
struct Provenanced {
    provenance: Provenance,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Provenance {
    captured_at: String,
    browser: Browser,
}

#[derive(Deserialize)]
struct Browser {
    name: String,
    version: String,
}

/// Pins `file` as sample `id`'s file of `kind`, for `reason`, in the repository's lock; prints
/// the previous pin's SHA-256 beside the new one.
pub fn pin(id: &str, kind: PinKind, file: &Path, reason: &str) -> anyhow::Result<()> {
    let manifest =
        corpus::Manifest::load(&corpus::manifest_path()).context("invalid corpus/manifest.toml")?;
    ensure!(
        manifest.get(id).is_some(),
        "no workbook `{id}` in the corpus manifest"
    );
    let path = corpus::capture_lock_path();
    let mut lock =
        corpus::load_capture_lock(&path).with_context(|| format!("invalid {}", path.display()))?;
    let pin = pin_of(id, kind, file, reason)?;
    let before = lock.get(id, kind).map(|p| p.sha256.clone());
    let after = pin.sha256.clone();
    set(&mut lock, pin)?;
    let text = lock.to_toml();
    let mut partial = path.as_os_str().to_owned();
    partial.push(".part");
    std::fs::write(&partial, &text).with_context(|| format!("cannot write {}", path.display()))?;
    std::fs::rename(&partial, &path)
        .with_context(|| format!("cannot replace {}", path.display()))?;
    match before {
        Some(before) if before == after => {
            eprintln!(
                "{id} {}: already pinned ({after}); reason updated",
                kind.as_str()
            );
        }
        Some(before) => eprintln!("{id} {}: pin {before} -> {after}", kind.as_str()),
        None => eprintln!("{id} {}: pinned {after}", kind.as_str()),
    }
    eprintln!(
        "commit corpus/{} with the reason and both hashes; every comparison of the sample reads \
         the new file from then on",
        rfm_ir::pins::CAPTURE_LOCK_FILE
    );
    Ok(())
}

/// The pin of `file` as sample `id`'s file of `kind`.
fn pin_of(id: &str, kind: PinKind, file: &Path, reason: &str) -> anyhow::Result<CapturePin> {
    let bytes = std::fs::read(file).with_context(|| format!("cannot read {}", file.display()))?;
    let read: Provenanced = serde_json::from_slice(&bytes).with_context(|| {
        format!(
            "{} is not a {} with its provenance",
            file.display(),
            kind.as_str()
        )
    })?;
    let reason = reason.trim();
    if reason.is_empty() || reason.contains(['\n', '\r']) {
        bail!("the reason must be one line of text");
    }
    Ok(CapturePin {
        id: id.to_owned(),
        kind,
        file: kind.file_name(id),
        sha256: corpus::file_sha256(file)
            .with_context(|| format!("cannot read {}", file.display()))?,
        captured_at: read.provenance.captured_at,
        browser: format!(
            "{} {}",
            read.provenance.browser.name, read.provenance.browser.version
        ),
        reason: reason.to_owned(),
    })
}

/// Sets a pin and checks the lock still holds.
fn set(lock: &mut CaptureLock, pin: CapturePin) -> anyhow::Result<()> {
    lock.set(pin);
    lock.validate().context("the new pin")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(dir: &Path, body: &str) -> std::path::PathBuf {
        let path = dir.join("x.json");
        std::fs::write(&path, body).unwrap();
        path
    }

    #[test]
    fn a_pin_reads_the_files_provenance_and_replaces_the_samples_pin() {
        let dir = tempfile::tempdir().unwrap();
        let body = r#"{"provenance":{"capturedAt":"2026-01-02T03:04:05Z","browser":{"name":"Edge","version":"1.2"}}}"#;
        let path = file(dir.path(), body);
        let pin = pin_of("lod", PinKind::Evidence, &path, " fresh view ").unwrap();
        assert_eq!(pin.file, "lod.evidence.json");
        assert_eq!(pin.sha256, corpus::file_sha256(&path).unwrap());
        assert_eq!(pin.captured_at, "2026-01-02T03:04:05Z");
        assert_eq!(pin.browser, "Edge 1.2");
        assert_eq!(pin.reason, "fresh view");

        let mut lock = corpus::capture_lock();
        let others = lock.pins.len();
        set(&mut lock, pin.clone()).unwrap();
        assert_eq!(lock.pins.len(), others, "replaced, not added");
        assert_eq!(lock.get("lod", PinKind::Evidence), Some(&pin));
        let text = lock.to_toml();
        assert_eq!(corpus::parse_capture_lock(&text).unwrap(), lock);
    }

    #[test]
    fn a_file_without_provenance_or_a_reason_on_two_lines_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let path = file(dir.path(), "{}");
        assert!(pin_of("lod", PinKind::Capture, &path, "r").is_err());
        let path = file(
            dir.path(),
            r#"{"provenance":{"capturedAt":"t","browser":{"name":"E","version":"1"}}}"#,
        );
        assert!(pin_of("lod", PinKind::Capture, &path, "a\nb").is_err());
    }
}
