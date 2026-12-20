//! The digest the corpus lock pins.
//!
//! The lock must change when a sample's content changes and only then. Two things change without
//! the content changing: the download service stamps the download time into each archive it
//! serves, and Tableau Public writes its own build number into the workbook as a comment
//! (`<!-- build 20263.26.1204.1727 -->`), which changes whenever the server is upgraded. The
//! digest therefore covers every archive entry's path and bytes and nothing of the archive's
//! metadata, and sets aside exactly that one comment and nothing else.

use std::io::{Cursor, Read};
use std::ops::Range;

use sha2::{Digest as _, Sha256};
use zip::ZipArchive;

use super::CorpusError;

/// Domain separator, so that the lock digest can never equal another digest of the same bytes.
const DOMAIN: &[u8] = b"rfm corpus lock digest v1\0";
const MAX_ENTRIES: usize = 100_000;
/// Uncompressed bytes read in total; entries are streamed, so this bounds time, not memory.
const MAX_CONTENT_BYTES: u64 = 16 * 1024 * 1024 * 1024;
/// The workbook XML is held in memory to set its build comment aside.
const MAX_WORKBOOK_BYTES: u64 = 1024 * 1024 * 1024;
const BUILD_COMMENT_OPEN: &[u8] = b"<!-- build ";
const BUILD_COMMENT_CLOSE: &[u8] = b"-->";
const UTF8_BOM: &[u8] = b"\xEF\xBB\xBF";

/// The lock digest of a packaged workbook.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LockDigest {
    /// Lowercase hexadecimal SHA-256 of a domain separator followed by, for each archive entry
    /// in order of its path's bytes, the path's length (8 bytes, little-endian), the path and
    /// the SHA-256 of the entry's uncompressed bytes. Directory entries count, with no bytes.
    /// The workbook XML (the one `.twb` entry at the archive's top level) is hashed without its
    /// build comment when it has one (see [`lock_digest`]).
    pub sha256: String,
    /// The version in the build comment that was set aside, if any; information only.
    pub build: Option<String>,
}

/// The digest the corpus lock pins for a packaged workbook (see [`LockDigest::sha256`]).
///
/// One comment is set aside, and only one: the first thing in the workbook XML after an
/// optional byte-order mark, XML declaration and whitespace, when it has exactly the form of
/// Tableau's build comment, `<!-- build ` then a version of digits and dots then one or more
/// spaces then `-->`. The bytes from `<!--` to `-->` are removed; the whitespace around them
/// stays. Any other difference, a second comment included, changes the digest. A workbook with
/// no such comment is hashed as it is.
///
/// # Errors
///
/// Returns [`CorpusError::Archive`] if the bytes are not a readable zip archive, an entry is
/// corrupt or encrypted, or the archive exceeds the bounds on entries and content.
pub fn lock_digest(bytes: &[u8]) -> Result<LockDigest, CorpusError> {
    let mut archive = ZipArchive::new(Cursor::new(bytes)).map_err(archive_error)?;
    if archive.len() > MAX_ENTRIES {
        return Err(CorpusError::Archive(format!(
            "{} entries, more than {MAX_ENTRIES}",
            archive.len()
        )));
    }
    let mut paths = Vec::with_capacity(archive.len());
    for index in 0..archive.len() {
        let entry = archive.by_index_raw(index).map_err(archive_error)?;
        paths.push((entry.name_raw().to_vec(), index));
    }
    // Sorting by (path, index) keeps the result deterministic even with duplicate paths.
    paths.sort();
    let workbook = match paths
        .iter()
        .filter(|(path, _)| is_top_level_workbook(path))
        .collect::<Vec<_>>()
        .as_slice()
    {
        [(_, index)] => Some(*index),
        _ => None,
    };

    let mut hasher = Sha256::new();
    hasher.update(DOMAIN);
    let mut budget = MAX_CONTENT_BYTES;
    let mut build = None;
    for (path, index) in &paths {
        let entry = archive.by_index(*index).map_err(archive_error)?;
        let digest = if Some(*index) == workbook {
            let xml = read_capped(entry, &mut budget, MAX_WORKBOOK_BYTES)?;
            match build_comment(&xml) {
                Some((range, version)) => {
                    build = Some(version);
                    let mut inner = Sha256::new();
                    inner.update(&xml[..range.start]);
                    inner.update(&xml[range.end..]);
                    <[u8; 32]>::from(inner.finalize())
                }
                None => <[u8; 32]>::from(Sha256::digest(&xml)),
            }
        } else {
            stream_digest(entry, &mut budget)?
        };
        hasher.update((path.len() as u64).to_le_bytes());
        hasher.update(path);
        hasher.update(digest);
    }
    Ok(LockDigest {
        sha256: hex(&hasher.finalize()),
        build,
    })
}

fn is_top_level_workbook(path: &[u8]) -> bool {
    !path.contains(&b'/')
        && !path.contains(&b'\\')
        && path.len() > 4
        && path[path.len() - 4..].eq_ignore_ascii_case(b".twb")
}

/// The byte range of the build comment and its version, when the workbook XML starts with one.
fn build_comment(xml: &[u8]) -> Option<(Range<usize>, String)> {
    let mut at = if xml.starts_with(UTF8_BOM) {
        UTF8_BOM.len()
    } else {
        0
    };
    at = skip_whitespace(xml, at);
    if xml[at..].starts_with(b"<?xml") {
        let close = find(&xml[at..], b"?>")?;
        at = skip_whitespace(xml, at + close + 2);
    }
    let start = at;
    let rest = xml[at..].strip_prefix(BUILD_COMMENT_OPEN)?;
    let version_len = rest
        .iter()
        .take_while(|b| b.is_ascii_digit() || **b == b'.')
        .count();
    let version = &rest[..version_len];
    let well_formed = version.first().is_some_and(u8::is_ascii_digit)
        && version.last().is_some_and(u8::is_ascii_digit)
        && !version.windows(2).any(|pair| pair == b"..");
    if !well_formed {
        return None;
    }
    let after = &rest[version_len..];
    let spaces = after.iter().take_while(|b| **b == b' ').count();
    if spaces == 0 || !after[spaces..].starts_with(BUILD_COMMENT_CLOSE) {
        return None;
    }
    let end = start + BUILD_COMMENT_OPEN.len() + version_len + spaces + BUILD_COMMENT_CLOSE.len();
    // The version is digits and dots, so it is ASCII.
    let version = String::from_utf8_lossy(version).into_owned();
    Some((start..end, version))
}

fn skip_whitespace(bytes: &[u8], from: usize) -> usize {
    from + bytes[from..]
        .iter()
        .take_while(|b| b.is_ascii_whitespace())
        .count()
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

/// Reads an entry whole, charging its bytes to `budget`, refusing more than `cap`.
fn read_capped(entry: impl Read, budget: &mut u64, cap: u64) -> Result<Vec<u8>, CorpusError> {
    let limit = cap.min(*budget);
    let mut bytes = Vec::new();
    entry
        .take(limit.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|e| CorpusError::Archive(e.to_string()))?;
    let read = bytes.len() as u64;
    if read > limit {
        return Err(CorpusError::Archive(format!(
            "the workbook XML exceeds {limit} bytes"
        )));
    }
    *budget -= read;
    Ok(bytes)
}

/// The SHA-256 of an entry's bytes, streamed, charging them to `budget`. The declared size is
/// untrusted, so the bound is enforced on the bytes actually read.
fn stream_digest(entry: impl Read, budget: &mut u64) -> Result<[u8; 32], CorpusError> {
    let mut capped = entry.take(budget.saturating_add(1));
    let mut hasher = Sha256::new();
    let mut buffer = vec![0_u8; 64 * 1024];
    loop {
        let n = capped
            .read(&mut buffer)
            .map_err(|e| CorpusError::Archive(e.to_string()))?;
        if n == 0 {
            break;
        }
        hasher.update(&buffer[..n]);
    }
    let read = budget.saturating_add(1) - capped.limit();
    if read > *budget {
        return Err(CorpusError::Archive(format!(
            "the archive holds more than {MAX_CONTENT_BYTES} bytes of content"
        )));
    }
    *budget -= read;
    Ok(hasher.finalize().into())
}

fn archive_error(error: zip::result::ZipError) -> CorpusError {
    CorpusError::Archive(error.to_string())
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes.iter().fold(String::with_capacity(64), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TwbxBuilder;

    const HEAD: &str = "<?xml version='1.0' encoding='utf-8' ?>\n\n";
    const BODY: &str = "\n<workbook version='18.1'>\n  <worksheets />\n</workbook>\n";
    const PAD: &str = "                               ";

    fn xml(comment: &str) -> String {
        format!("{HEAD}{comment}{BODY}")
    }

    fn build_comment_of(version: &str) -> String {
        format!("<!-- build {version}{PAD}-->")
    }

    fn twbx(xml: &str, extract: &[u8]) -> Vec<u8> {
        TwbxBuilder::new()
            .file("Data/Extracts/book.hyper", extract.to_vec())
            .file("Book.twb", xml.to_owned())
            .build()
    }

    fn digest(bytes: &[u8]) -> LockDigest {
        lock_digest(bytes).unwrap()
    }

    /// The digest computed by hand from the definition, for entries given as (path, bytes).
    fn by_definition(entries: &[(&str, &[u8])]) -> String {
        let mut sorted = entries.to_vec();
        sorted.sort();
        let mut hasher = Sha256::new();
        hasher.update(DOMAIN);
        for (path, bytes) in sorted {
            hasher.update((path.len() as u64).to_le_bytes());
            hasher.update(path.as_bytes());
            hasher.update(Sha256::digest(bytes));
        }
        hex(&hasher.finalize())
    }

    #[test]
    fn containers_that_differ_only_in_the_build_comment_are_equal() {
        let old = digest(&twbx(
            &xml(&build_comment_of("20263.26.1204.1727")),
            b"rows",
        ));
        let new = digest(&twbx(
            &xml(&build_comment_of("20263.26.1208.2317")),
            b"rows",
        ));
        assert_eq!(old.sha256, new.sha256);
        assert_eq!(old.build.as_deref(), Some("20263.26.1204.1727"));
        assert_eq!(new.build.as_deref(), Some("20263.26.1208.2317"));
        // Exactly the comment's bytes are set aside; the whitespace around it stays.
        let without = format!("{HEAD}{BODY}");
        assert_eq!(
            old.sha256,
            by_definition(&[
                ("Book.twb", without.as_bytes()),
                ("Data/Extracts/book.hyper", b"rows")
            ])
        );
    }

    #[test]
    fn any_other_difference_changes_the_digest() {
        let comment = build_comment_of("20263.26.1204.1727");
        let base = digest(&twbx(&xml(&comment), b"rows")).sha256;
        let one_workbook_byte = xml(&comment).replace("18.1", "18.2");
        assert_ne!(base, digest(&twbx(&one_workbook_byte, b"rows")).sha256);
        assert_ne!(base, digest(&twbx(&xml(&comment), b"rowz")).sha256);
        let added = TwbxBuilder::new()
            .file("Data/Extracts/book.hyper", b"rows".to_vec())
            .file("Book.twb", xml(&comment))
            .file("Image/logo.png", b"png".to_vec())
            .build();
        assert_ne!(base, digest(&added).sha256);
        let added_directory = TwbxBuilder::new()
            .file("Data/Extracts/book.hyper", b"rows".to_vec())
            .file("Book.twb", xml(&comment))
            .directory("Image/")
            .build();
        assert_ne!(base, digest(&added_directory).sha256);
    }

    #[test]
    fn only_the_first_comment_is_set_aside_and_only_in_the_build_form() {
        let first = build_comment_of("20263.26.1204.1727");
        let second = |version: &str| format!("{first}\n{}", build_comment_of(version));
        assert_ne!(
            digest(&twbx(&xml(&second("1.1")), b"")).sha256,
            digest(&twbx(&xml(&second("1.2")), b"")).sha256,
            "a second build comment is content"
        );
        for (a, b) in [
            ("<!-- saved 1 -->", "<!-- saved 2 -->"),
            ("<!--  build 1.1 -->", "<!--  build 1.2 -->"),
            ("<!-- build 1.1-->", "<!-- build 1.2-->"),
            ("<!-- build v1 -->", "<!-- build v2 -->"),
            ("<!-- build 1.1 extra -->", "<!-- build 1.2 extra -->"),
        ] {
            let (da, db) = (digest(&twbx(&xml(a), b"")), digest(&twbx(&xml(b), b"")));
            assert_ne!(da.sha256, db.sha256, "{a}");
            assert_eq!(da.build, None, "{a}");
        }
        // After the root element a build comment is content too.
        let late =
            |version: &str| format!("{HEAD}<workbook>{}</workbook>", build_comment_of(version));
        assert_ne!(
            digest(&twbx(&late("1.1"), b"")).sha256,
            digest(&twbx(&late("1.2"), b"")).sha256
        );
    }

    #[test]
    fn a_workbook_without_a_build_comment_digests_as_it_is() {
        let plain = xml("");
        let digest = digest(&twbx(&plain, b"rows"));
        assert_eq!(digest.build, None);
        assert_eq!(
            digest.sha256,
            by_definition(&[
                ("Book.twb", plain.as_bytes()),
                ("Data/Extracts/book.hyper", b"rows")
            ])
        );
    }

    #[test]
    fn the_comment_is_set_aside_only_in_the_one_top_level_workbook() {
        let comment = |version: &str| xml(&build_comment_of(version));
        let nested = |version: &str| {
            TwbxBuilder::new()
                .file("Book.twb", xml(""))
                .file("Old/Book.twb", comment(version))
                .build()
        };
        assert_ne!(digest(&nested("1.1")).sha256, digest(&nested("1.2")).sha256);
        let two = |version: &str| {
            TwbxBuilder::new()
                .file("A.twb", comment(version))
                .file("B.twb", xml(""))
                .build()
        };
        assert_ne!(digest(&two("1.1")).sha256, digest(&two("1.2")).sha256);
    }

    #[test]
    fn entry_order_and_archive_metadata_do_not_count() {
        let comment = build_comment_of("1.1");
        let reordered = TwbxBuilder::new()
            .file("Book.twb", xml(&comment))
            .file("Data/Extracts/book.hyper", b"rows".to_vec())
            .build();
        assert_eq!(
            digest(&twbx(&xml(&comment), b"rows")).sha256,
            digest(&reordered).sha256
        );
    }

    #[test]
    fn a_byte_order_mark_before_the_declaration_is_allowed() {
        let with_bom = |version: &str| format!("\u{feff}{}", xml(&build_comment_of(version)));
        let a = digest(&twbx(&with_bom("1.1"), b""));
        assert_eq!(a.sha256, digest(&twbx(&with_bom("1.2"), b"")).sha256);
        assert_eq!(a.build.as_deref(), Some("1.1"));
    }

    #[test]
    fn a_file_that_is_not_an_archive_is_an_error() {
        assert!(matches!(
            lock_digest(b"<workbook />"),
            Err(CorpusError::Archive(_))
        ));
    }
}
