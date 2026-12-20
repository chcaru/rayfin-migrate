//! Tests of the content digest: stable under archive metadata, sensitive to names and content.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test helpers may panic"
)]

use std::fs::File;
use std::io::{Cursor, Write as _};

use rfm_tableau::{Error, Limits, content_sha256};
use rfm_testkit::TwbxBuilder;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, DateTime, ZipWriter};

const WORKBOOK: &[u8] = b"<workbook version='18.1'/>";
const ASSET: &[u8] = b"x,y\n1,2\n";

fn digest(bytes: &[u8]) -> Result<String, Error> {
    content_sha256(Cursor::new(bytes), "input", &Limits::default())
}

/// Builds an archive from `(name, content)` entries with the given timestamp and compression.
fn archive(entries: &[(&str, &[u8])], time: DateTime, method: CompressionMethod) -> Vec<u8> {
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default()
        .compression_method(method)
        .last_modified_time(time);
    for (name, content) in entries {
        writer.start_file(*name, options).unwrap();
        writer.write_all(content).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

fn date(year: u16, second: u8) -> DateTime {
    DateTime::from_date_and_time(year, 1, 2, 3, 4, second).unwrap()
}

#[test]
fn ignores_timestamps_compression_order_and_directories() {
    let base = archive(
        &[("Book.twb", WORKBOOK), ("Data/a.csv", ASSET)],
        date(2020, 0),
        CompressionMethod::Deflated,
    );
    let restamped = archive(
        &[("Data/a.csv", ASSET), ("Book.twb", WORKBOOK)],
        date(2026, 58),
        CompressionMethod::Stored,
    );
    let with_directory = TwbxBuilder::new()
        .directory("Data/")
        .file("Data/a.csv", ASSET)
        .file("Book.twb", WORKBOOK)
        .build();
    assert_ne!(base, restamped);
    let expected = digest(&base).unwrap();
    assert_eq!(expected.len(), 64);
    assert_eq!(digest(&restamped).unwrap(), expected);
    assert_eq!(digest(&with_directory).unwrap(), expected);
}

#[test]
fn changes_with_any_name_or_content() {
    let time = date(2020, 0);
    let deflated = CompressionMethod::Deflated;
    let base = digest(&archive(
        &[("Book.twb", WORKBOOK), ("Data/a.csv", ASSET)],
        time,
        deflated,
    ))
    .unwrap();
    let variants = [
        archive(
            &[("Book.twb", WORKBOOK), ("Data/b.csv", ASSET)],
            time,
            deflated,
        ),
        archive(
            &[("Book.twb", WORKBOOK), ("Data/a.csv", b"x,y\n1,3\n")],
            time,
            deflated,
        ),
        archive(&[("Book.twb", WORKBOOK)], time, deflated),
        // Moving bytes between a name and its content must not collide.
        archive(
            &[("Book.twb", WORKBOOK), ("Data/a.cs", b"vx,y\n1,2\n")],
            time,
            deflated,
        ),
    ];
    for variant in &variants {
        assert_ne!(digest(variant).unwrap(), base);
    }
}

#[test]
fn hashes_a_plain_workbook_as_its_bytes() {
    use sha2::{Digest, Sha256};
    let expected: String = Sha256::digest(WORKBOOK)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    assert_eq!(digest(WORKBOOK).unwrap(), expected);
}

#[test]
fn enforces_the_content_limit() {
    let bytes = archive(
        &[("Book.twb", WORKBOOK), ("Data/a.csv", ASSET)],
        date(2020, 0),
        CompressionMethod::Deflated,
    );
    let total = (WORKBOOK.len() + ASSET.len()) as u64;
    let limits = |max_content_bytes| Limits {
        max_content_bytes,
        ..Limits::default()
    };
    assert!(content_sha256(Cursor::new(&bytes), "input", &limits(total)).is_ok());
    assert!(matches!(
        content_sha256(Cursor::new(&bytes), "input", &limits(total - 1)),
        Err(Error::TooLarge { .. })
    ));
}

#[test]
fn rejects_unsafe_names_and_never_panics() {
    let unsafe_archive = TwbxBuilder::minimal().file("../evil.csv", ASSET).build();
    assert!(matches!(
        digest(&unsafe_archive),
        Err(Error::UnsafeEntryName { .. })
    ));

    let bytes = TwbxBuilder::minimal().file("Data/a.csv", ASSET).build();
    for len in 0..bytes.len() {
        let _ = digest(&bytes[..len]);
    }
    for i in 0..bytes.len() {
        let mut corrupted = bytes.clone();
        corrupted[i] ^= 0xFF;
        let _ = digest(&corrupted);
    }
}

#[test]
fn corpus_workbooks_match_the_lock() {
    let lock = rfm_testkit::corpus::Lock::load(&rfm_testkit::corpus::lock_path()).unwrap();
    for (id, path) in rfm_testkit::corpus::all() {
        content_sha256(File::open(&path).unwrap(), &id, &Limits::default())
            .unwrap_or_else(|e| panic!("{id}: {e}"));
        let pinned = rfm_testkit::corpus::lock_digest(&std::fs::read(&path).unwrap())
            .unwrap_or_else(|e| panic!("{id}: {e}"));
        assert_eq!(
            lock.content_sha256(&id),
            Some(pinned.sha256.as_str()),
            "{id}: the workbook does not match corpus/manifest.lock.toml; \
             run `cargo xtask corpus fetch`"
        );
    }
}
