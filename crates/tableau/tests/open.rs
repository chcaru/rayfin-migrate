//! Tests of the file layer: plain and packaged workbooks, encodings, and malformed or hostile
//! input, which must produce typed errors and never panic.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test helpers may panic"
)]

use std::io::Cursor;

use rfm_tableau::{Asset, Error, Limits, RawWorkbook, open, open_with, read};
use rfm_testkit::{Fixture, SYNTHETIC_SOURCE_BUILD, SYNTHETIC_VERSION, TwbxBuilder, workbook_xml};
use sha2::{Digest, Sha256};

fn xml() -> String {
    workbook_xml(SYNTHETIC_VERSION, SYNTHETIC_SOURCE_BUILD)
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn read_bytes(bytes: &[u8]) -> Result<RawWorkbook, Error> {
    read(Cursor::new(bytes), "input", &Limits::default())
}

#[test]
fn reads_a_plain_workbook() {
    let fixture = Fixture::new("Book.twb", xml().as_bytes());
    let workbook = open(fixture.path()).unwrap();
    assert_eq!(workbook.xml, xml());
    assert!(workbook.assets.is_empty());
    assert_eq!(workbook.source.file_name, "Book.twb");
    assert_eq!(workbook.source.sha256, sha256_hex(xml().as_bytes()));
    assert_eq!(workbook.source.twb_bytes, xml().len() as u64);
    assert!(!workbook.source.packaged);
}

#[test]
fn strips_the_utf8_byte_order_mark_but_counts_it() {
    let bytes = [b"\xEF\xBB\xBF".as_slice(), xml().as_bytes()].concat();
    let plain = read_bytes(&bytes).unwrap();
    assert_eq!(plain.xml, xml());
    assert_eq!(plain.source.twb_bytes, bytes.len() as u64);

    let packaged = read_bytes(&TwbxBuilder::new().file("Book.twb", bytes.clone()).build()).unwrap();
    assert_eq!(packaged.xml, xml());
    assert_eq!(packaged.source.twb_bytes, bytes.len() as u64);
}

#[test]
fn reads_a_packaged_workbook_without_extracting_it() {
    let fixture = TwbxBuilder::new()
        .file("Data/Extracts/b.hyper", vec![7_u8; 100])
        .directory("Image/")
        .file("Book.twb", xml())
        .file("Image/a.png", vec![1_u8; 10])
        .write_temp("book.twbx");
    let workbook = open(fixture.path()).unwrap();

    assert_eq!(workbook.xml, xml());
    assert_eq!(
        workbook.assets,
        [
            Asset {
                name: "Data/Extracts/b.hyper".to_owned(),
                size: 100
            },
            Asset {
                name: "Image/a.png".to_owned(),
                size: 10
            },
        ]
    );
    let file_bytes = std::fs::read(fixture.path()).unwrap();
    assert_eq!(workbook.source.sha256, sha256_hex(&file_bytes));
    assert_eq!(workbook.source.twb_bytes, xml().len() as u64);
    assert!(workbook.source.packaged);
    let entries: Vec<_> = std::fs::read_dir(fixture.dir()).unwrap().collect();
    assert_eq!(
        entries.len(),
        1,
        "nothing may be extracted next to the archive"
    );
}

#[test]
fn detects_the_format_from_content_not_extension() {
    let fixture = TwbxBuilder::minimal().write_temp("Book.twb");
    assert!(open(fixture.path()).unwrap().source.packaged);
}

#[test]
fn rejects_an_archive_without_a_workbook() {
    let bytes = TwbxBuilder::new().file("Data/a.csv", "x\n").build();
    assert!(matches!(read_bytes(&bytes), Err(Error::NoWorkbook)));
    let empty = TwbxBuilder::new().build();
    assert!(matches!(read_bytes(&empty), Err(Error::NoWorkbook)));
}

#[test]
fn rejects_an_archive_with_several_workbooks() {
    let bytes = TwbxBuilder::new()
        .file("A.twb", xml())
        .file("nested/B.TWB", xml())
        .build();
    match read_bytes(&bytes) {
        Err(Error::MultipleWorkbooks { names }) => assert_eq!(names, ["A.twb", "nested/B.TWB"]),
        other => panic!("expected MultipleWorkbooks, got {other:?}"),
    }
}

#[test]
fn rejects_files_that_are_neither_zip_nor_xml() {
    for bytes in [
        b"".as_slice(),
        b"   \n\t ",
        b"hello world",
        b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR",
        b"{\"workbook\": true}",
        b"\xEF\xBB\xBFnot xml",
    ] {
        assert!(
            matches!(read_bytes(bytes), Err(Error::UnrecognizedFormat { .. })),
            "{bytes:?} should be rejected"
        );
    }
}

#[test]
fn rejects_a_workbook_entry_that_is_not_xml() {
    let bytes = TwbxBuilder::new().file("Book.twb", "not xml").build();
    assert!(matches!(read_bytes(&bytes), Err(Error::NotXml { .. })));
}

#[test]
fn rejects_unsafe_entry_names() {
    for name in [
        "../evil.png",
        "Data/../../evil.twb",
        "/abs/evil.png",
        "C:/evil.png",
    ] {
        let bytes = TwbxBuilder::minimal().file(name, "x").build();
        match read_bytes(&bytes) {
            Err(Error::UnsafeEntryName { name: reported }) => assert_eq!(reported, name),
            other => panic!("{name:?}: expected UnsafeEntryName, got {other:?}"),
        }
    }
}

#[test]
fn enforces_the_workbook_size_cap() {
    let limits = Limits {
        max_twb_bytes: 16,
        ..Limits::default()
    };
    let plain = read(Cursor::new(xml().into_bytes()), "Book.twb", &limits);
    assert!(matches!(plain, Err(Error::TooLarge { limit: 16, .. })));

    let fixture = TwbxBuilder::minimal().write_temp("book.twbx");
    let packaged = open_with(fixture.path(), &limits);
    assert!(matches!(packaged, Err(Error::TooLarge { limit: 16, .. })));
}

#[test]
fn enforces_the_entry_count_cap() {
    let limits = Limits {
        max_entries: 2,
        ..Limits::default()
    };
    let bytes = TwbxBuilder::minimal().file("a", "").file("b", "").build();
    let result = read(Cursor::new(bytes), "book.twbx", &limits);
    assert!(matches!(
        result,
        Err(Error::TooManyEntries { count: 3, limit: 2 })
    ));
}

#[test]
fn reports_unsupported_and_invalid_encodings() {
    let utf16: Vec<u8> = [0xFF, 0xFE]
        .into_iter()
        .chain("<workbook/>".encode_utf16().flat_map(u16::to_le_bytes))
        .collect();
    assert!(matches!(
        read_bytes(&utf16),
        Err(Error::UnsupportedEncoding {
            encoding: "UTF-16",
            ..
        })
    ));

    let latin1 = b"<workbook name='caf\xE9'/>";
    assert!(matches!(
        read_bytes(latin1),
        Err(Error::InvalidUtf8 {
            valid_up_to: 19,
            ..
        })
    ));
}

#[test]
fn reports_a_missing_file() {
    let fixture = Fixture::new("present.twb", b"<workbook/>");
    let missing = fixture.dir().join("missing.twbx");
    assert!(matches!(open(missing), Err(Error::Open { .. })));
}

#[test]
fn never_panics_on_truncated_or_corrupted_archives() {
    let bytes = TwbxBuilder::minimal()
        .file("Data/a.csv", "x,y\n1,2\n")
        .build();
    for len in 0..bytes.len() {
        let _ = read_bytes(&bytes[..len]);
    }
    for i in 0..bytes.len() {
        let mut corrupted = bytes.clone();
        corrupted[i] ^= 0xFF;
        let _ = read_bytes(&corrupted);
    }
}

#[test]
fn reads_every_corpus_workbook() {
    for (id, path) in rfm_testkit::corpus::all() {
        let workbook = open(&path).unwrap_or_else(|e| panic!("{id}: {e}"));
        assert!(
            workbook.source.packaged,
            "{id}: expected a packaged workbook"
        );
        assert!(
            workbook.xml.trim_start().starts_with('<'),
            "{id}: workbook XML expected"
        );
        assert!(
            workbook.source.twb_bytes >= workbook.xml.len() as u64,
            "{id}: stored size must cover the decoded document"
        );
    }
}
