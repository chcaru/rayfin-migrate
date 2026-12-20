//! The file layer on synthetic template packages: what is accepted, how parts are classified,
//! and what is refused.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test helpers may panic"
)]
#![allow(clippy::disallowed_types, reason = "synthetic input and expectations")]

use std::cell::Cell;
use std::collections::BTreeMap;
use std::io::{self, Cursor, Read, Seek, SeekFrom, Write};

use rfm_access::{Error, Limits, Package, PartKind, Spent, read, read_inventory};
use rfm_testkit::TwbxBuilder;
use rfm_testkit::access::{TEMPLATE_XML, fixture, template_package};
use serde_json::{Value, json};
use zip::ZipWriter;
use zip::result::ZipError;
use zip::write::SimpleFileOptions;

fn read_bytes(bytes: Vec<u8>) -> Result<Package, Error> {
    read(Cursor::new(bytes), "synthetic.accdt", &Limits::default())
}

struct ReadCount<'a, R> {
    reader: R,
    bytes: &'a Cell<usize>,
    seeks: &'a Cell<usize>,
}

impl<R: Read> Read for ReadCount<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let count = self.reader.read(buf)?;
        self.bytes.set(self.bytes.get() + count);
        Ok(count)
    }
}

impl<R: Seek> Seek for ReadCount<'_, R> {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        self.seeks.set(self.seeks.get() + 1);
        self.reader.seek(position)
    }
}

fn read_counted(bytes: Vec<u8>, limits: &Limits) -> (Result<Package, Error>, usize) {
    let (result, bytes, _) = read_and_seek_counted(bytes, limits);
    (result, bytes)
}

fn read_and_seek_counted(
    bytes: Vec<u8>,
    limits: &Limits,
) -> (Result<Package, Error>, usize, usize) {
    let count = Cell::new(0);
    let seeks = Cell::new(0);
    let reader = ReadCount {
        reader: Cursor::new(bytes),
        bytes: &count,
        seeks: &seeks,
    };
    let result = read(reader, "synthetic.accdt", limits);
    (result, count.get(), seeks.get())
}

fn plain_zip32() -> Vec<u8> {
    TwbxBuilder::new()
        .file("template/template.xml", TEMPLATE_XML)
        .build()
}

#[expect(clippy::disallowed_methods, reason = "synthetic ZIP field width")]
fn directory_offset(zip: &[u8]) -> usize {
    let end = zip.len() - 22;
    u32::from_le_bytes(zip[end + 16..end + 20].try_into().unwrap()) as usize
}

fn assert_layout_refusal(zip: Vec<u8>, limits: &Limits, reason: &str, max_read: usize) {
    let (result, read) = read_counted(zip, limits);
    let error = result.unwrap_err();
    assert!(
        matches!(&error, Error::Zip(ZipError::InvalidArchive(message)) if message == reason),
        "{error:?}"
    );
    assert!(read <= max_read, "read {read} bytes, allowed {max_read}");
}

#[test]
fn each_synthetic_fixture_has_the_expected_parts_by_kind() {
    for (name, expected) in [
        ("synthetic1", include_str!("expected/synthetic1.json")),
        ("synthetic2", include_str!("expected/synthetic2.json")),
        ("synthetic3", include_str!("expected/synthetic3.json")),
        ("synthetic4", include_str!("expected/synthetic4.json")),
    ] {
        let package = read_bytes(fixture(name).build()).unwrap();
        let mut by_kind = BTreeMap::<_, usize>::new();
        for part in &package.parts {
            *by_kind.entry(part.kind).or_default() += 1;
        }
        let expected: Value = serde_json::from_str(expected).unwrap();
        assert_eq!(
            json!({ "total": package.parts.len(), "byKind": by_kind }),
            expected["parts"],
            "{name}"
        );
    }
}

#[test]
fn a_package_lists_its_parts_by_kind() {
    let package = read_bytes(template_package().build()).unwrap();

    assert_eq!(package.source.file_name, "synthetic.accdt");
    assert_eq!(package.source.sha256.len(), 64);
    assert!(package.source.bytes > 0);

    assert_eq!(package.count(PartKind::Table), 2);
    assert_eq!(package.count(PartKind::TableRows), 1);
    assert_eq!(package.count(PartKind::LinkedTable), 1);
    assert_eq!(package.count(PartKind::DataMacro), 1);
    assert_eq!(package.count(PartKind::Query), 2);
    assert_eq!(package.count(PartKind::Form), 1);
    assert_eq!(package.count(PartKind::Report), 1);
    assert_eq!(package.count(PartKind::Macro), 1);
    assert_eq!(package.count(PartKind::Module), 1);

    assert_eq!(package.count(PartKind::Template), 1);
    assert_eq!(package.count(PartKind::Relationships), 1);
    assert_eq!(package.count(PartKind::NavigationPane), 1);
    assert_eq!(package.count(PartKind::DatabaseProperties), 1);
    assert_eq!(package.count(PartKind::CodeReferences), 1);
    assert_eq!(package.count(PartKind::ObjectProperties), 1);
    assert_eq!(package.count(PartKind::Resource), 1);
    assert_eq!(package.count(PartKind::Packaging), 5);
    assert_eq!(package.count(PartKind::Unrecognised), 0);
    // The directory entry is not a part.
    assert_eq!(package.parts.len(), 23);
}

#[test]
fn every_file_entry_is_listed_by_its_input_name() {
    let files = [
        ("notes.txt", "a part of no known kind"),
        ("template/template.xml", TEMPLATE_XML),
        ("template/database/objects/queryItems.txt", "Version =21\n"),
        ("template/_rels/template.xml.rels", "<Relationships/>"),
    ];
    let builder = files.into_iter().fold(
        TwbxBuilder::new().directory("template/database/objects/"),
        |builder, (name, data)| builder.file(name, data),
    );
    let package = read_bytes(builder.build()).unwrap();
    let actual: Vec<_> = package
        .parts
        .iter()
        .map(|part| part.name.as_str())
        .collect();
    let mut expected = files.map(|(name, _)| name);
    expected.sort_unstable();
    assert_eq!(actual, expected);
}

#[test]
fn a_part_of_no_known_kind_is_listed_as_unrecognised() {
    let bytes = template_package()
        .file("template/database/objects/widgetGauge.txt", "x")
        .file("notes.txt", "x")
        .build();
    let package = read_bytes(bytes).unwrap();
    let unrecognised: Vec<&str> = package
        .parts
        .iter()
        .filter(|part| part.kind == PartKind::Unrecognised)
        .map(|part| part.name.as_str())
        .collect();
    assert_eq!(
        unrecognised,
        ["notes.txt", "template/database/objects/widgetGauge.txt"]
    );
}

#[test]
fn the_parts_are_sorted_whatever_the_order_of_the_archive() {
    let forward = TwbxBuilder::new()
        .file("template/template.xml", TEMPLATE_XML)
        .file("template/database/objects/tableA.xsd", "a")
        .file("template/database/objects/tableB.xsd", "b")
        .build();
    let backward = TwbxBuilder::new()
        .file("template/database/objects/tableB.xsd", "b")
        .file("template/database/objects/tableA.xsd", "a")
        .file("template/template.xml", TEMPLATE_XML)
        .build();
    let forward = read_bytes(forward).unwrap();
    let backward = read_bytes(backward).unwrap();
    assert_eq!(forward.parts, backward.parts);
    assert_eq!(
        forward
            .parts
            .iter()
            .map(|part| part.name.as_str())
            .collect::<Vec<_>>(),
        [
            "template/database/objects/tableA.xsd",
            "template/database/objects/tableB.xsd",
            "template/template.xml",
        ]
    );
}

#[test]
fn a_package_serializes_in_camel_case() {
    let bytes = TwbxBuilder::new()
        .file("template/template.xml", TEMPLATE_XML)
        .file("template/database/objects/tableA.xsd", "abc")
        .build();
    let package = read_bytes(bytes).unwrap();
    let json = serde_json::to_value(&package).unwrap();
    assert_eq!(json["source"]["fileName"], "synthetic.accdt");
    assert_eq!(
        json["parts"][0],
        serde_json::json!({
            "name": "template/database/objects/tableA.xsd",
            "size": 3,
            "kind": "table"
        })
    );
    assert_eq!(
        json["parts"][1],
        serde_json::json!({
            "name": "template/template.xml",
            "size": TEMPLATE_XML.len(),
            "kind": "template"
        })
    );
}

#[test]
fn a_database_file_is_refused_with_what_to_do() {
    for (header, format) in [
        (&b"\x00\x01\x00\x00Standard ACE DB\x00"[..], ".accdb"),
        (&b"\x00\x01\x00\x00Standard Jet DB\x00"[..], ".mdb"),
    ] {
        let mut bytes = header.to_vec();
        bytes.resize(4096, 0);
        let error = read(Cursor::new(bytes), "orders.accdb", &Limits::default()).unwrap_err();
        assert!(
            matches!(&error, Error::Database { file_name, format: f } if file_name == "orders.accdb" && *f == format),
            "{error:?}"
        );
        let message = error.to_string();
        assert!(message.contains("save it as a template"), "{message}");
    }
}

#[test]
fn a_zip_archive_that_is_no_template_is_refused() {
    let workbook = TwbxBuilder::new().file("Book.twb", "<workbook/>").build();
    let error = read_bytes(workbook).unwrap_err();
    assert!(matches!(error, Error::NotATemplate { .. }), "{error:?}");
    assert!(error.to_string().contains("template/template.xml"));
}

#[test]
fn a_file_that_is_no_archive_is_refused_from_its_first_bytes() {
    for bytes in [
        Vec::new(),
        b"<workbook/>".to_vec(),
        vec![0_u8; 1024],
        b"PK".to_vec(),
    ] {
        let error = read_bytes(bytes).unwrap_err();
        assert!(
            matches!(error, Error::UnrecognizedFormat { .. }),
            "{error:?}"
        );
    }
}

#[test]
fn a_truncated_archive_is_an_error_not_a_panic() {
    let mut bytes = template_package().build();
    bytes.truncate(bytes.len() / 2);
    let error = read_bytes(bytes).unwrap_err();
    assert!(matches!(error, Error::Zip(_)), "{error:?}");
}

#[test]
fn a_local_header_that_disagrees_with_the_directory_is_refused_without_entry_text() {
    const NAME: &str = "planted-directory-header.txt";
    let mut bytes = TwbxBuilder::new()
        .file(NAME, "planted-file-contents")
        .file("template/template.xml", TEMPLATE_XML)
        .build();
    assert_eq!(
        read_bytes(bytes.clone()).unwrap().count(PartKind::Template),
        1
    );

    // Rewrite only the first local header's name, immediately after its 30 fixed bytes.
    assert_eq!(&bytes[..4], b"PK\x03\x04");
    let local_name = &mut bytes[30..30 + NAME.len()];
    assert_eq!(local_name, NAME.as_bytes());
    local_name.copy_from_slice(b"planted-different-header.txt");

    let error = read_bytes(bytes).unwrap_err();
    assert!(
        matches!(error, Error::InconsistentEntryHeaders),
        "{error:?}"
    );
    assert!(!format!("{error} {error:?}").contains("planted-"));
}

#[test]
fn a_local_entry_unlisted_in_the_complete_directory_is_still_refused() {
    let mut bytes = TwbxBuilder::new()
        .file("template/template.xml", TEMPLATE_XML)
        .file("a", "")
        .build();
    let end = bytes.len() - 22;
    let second = end - 47;
    assert_eq!(&bytes[second..second + 4], b"PK\x01\x02");
    assert_eq!(&bytes[second + 46..end], b"a");
    bytes.drain(second..end);
    // The surviving central record fills the directory; only the local entry has no match.
    #[expect(clippy::disallowed_methods, reason = "synthetic ZIP field width")]
    let size = u32::from_le_bytes(bytes[second + 12..second + 16].try_into().unwrap()) - 47;
    bytes[second + 8..second + 12].copy_from_slice(&[1, 0, 1, 0]);
    bytes[second + 12..second + 16].copy_from_slice(&size.to_le_bytes());
    let error = read_bytes(bytes).unwrap_err();
    assert!(matches!(error, Error::LocalEntryGap), "{error:?}");
}

const LOCAL_LAYOUT_READ_LIMIT: usize = 4_096;

fn insert_local_gap(zip: &mut Vec<u8>, at: usize, padding: &[u8]) {
    let directory = directory_offset(zip);
    assert!(at <= directory);
    let end = zip.len() - 22;
    #[expect(clippy::disallowed_methods, reason = "synthetic ZIP field width")]
    let new_directory = u32::try_from(directory + padding.len()).unwrap();
    zip[end + 16..end + 20].copy_from_slice(&new_directory.to_le_bytes());
    zip.splice(at..at, padding.iter().copied());
}

fn with_middle_gap(length: usize) -> Vec<u8> {
    let mut zip = TwbxBuilder::new()
        .file("a", "")
        .file("template/template.xml", TEMPLATE_XML)
        .build();
    let second = directory_offset(&zip) + 47;
    let field = &mut zip[second + 42..second + 46];
    #[expect(clippy::disallowed_methods, reason = "synthetic ZIP field width")]
    let location = u32::from_le_bytes(field.try_into().unwrap());
    #[expect(clippy::disallowed_methods, reason = "synthetic ZIP field width")]
    field.copy_from_slice(&(location + u32::try_from(length).unwrap()).to_le_bytes());
    insert_local_gap(&mut zip, location as usize, &vec![0; length]);
    zip
}

fn assert_local_gap(zip: Vec<u8>) {
    let (result, read) = read_counted(zip, &Limits::default());
    let error = result.unwrap_err();
    assert!(matches!(error, Error::LocalEntryGap), "{error:?}");
    assert!(read < LOCAL_LAYOUT_READ_LIMIT, "read {read} bytes");
}

#[test]
fn a_local_entry_range_cannot_extend_into_the_next_header() {
    let mut zip = TwbxBuilder::new()
        .file("a", "a")
        .file("b", "b")
        .file("template/template.xml", TEMPLATE_XML)
        .build();
    let first = directory_offset(&zip);
    // The declared compressed data extends one byte into the next header.
    let field = &mut zip[first + 20..first + 24];
    #[expect(clippy::disallowed_methods, reason = "synthetic ZIP field width")]
    let length = u32::from_le_bytes(field.try_into().unwrap());
    field.copy_from_slice(&(length + 1).to_le_bytes());
    let (result, read) = read_counted(zip, &Limits::default());
    let error = result.unwrap_err();
    assert!(matches!(error, Error::OverlappingEntryRanges), "{error:?}");
    assert!(read < LOCAL_LAYOUT_READ_LIMIT, "read {read} bytes");
}

#[test]
fn a_local_extra_field_claim_cannot_cover_the_next_header() {
    let mut zip = TwbxBuilder::new()
        .file("a", "")
        .file("template/template.xml", TEMPLATE_XML)
        .build();
    zip[28..30].copy_from_slice(&u16::MAX.to_le_bytes());
    let (result, read) = read_counted(zip, &Limits::default());
    let error = result.unwrap_err();
    assert!(matches!(error, Error::OverlappingEntryRanges), "{error:?}");
    assert!(read < LOCAL_LAYOUT_READ_LIMIT, "read {read} bytes");
}

#[test]
fn a_gap_between_entries_must_be_shorter_than_a_local_header() {
    assert_local_gap(with_middle_gap(30));

    let (result, read) = read_counted(with_middle_gap(29), &Limits::default());
    assert_eq!(result.unwrap().parts.len(), 2);
    assert!(read < LOCAL_LAYOUT_READ_LIMIT, "read {read} bytes");
}

#[test]
fn a_local_header_sized_gap_is_refused_at_either_end_of_the_local_area() {
    let mut leading = plain_zip32();
    let directory = directory_offset(&leading);
    leading[directory + 42..directory + 46].copy_from_slice(&30_u32.to_le_bytes());
    let mut padding = [0; 30];
    padding[..4].copy_from_slice(b"PK\x03\x04");
    insert_local_gap(&mut leading, 0, &padding);
    assert_local_gap(leading);

    let mut trailing = plain_zip32();
    let directory = directory_offset(&trailing);
    insert_local_gap(&mut trailing, directory, &[0; 30]);
    assert_local_gap(trailing);
}

#[test]
fn a_24_byte_data_descriptor_fits_after_a_local_entry() {
    let mut writer = ZipWriter::new_stream(Vec::new());
    writer
        .start_file(
            "template/template.xml",
            SimpleFileOptions::default().large_file(true),
        )
        .unwrap();
    writer.write_all(TEMPLATE_XML.as_bytes()).unwrap();
    let zip = writer.finish().unwrap().into_inner();
    let descriptor = directory_offset(&zip) - 24;
    assert_eq!(&zip[descriptor..descriptor + 4], b"PK\x07\x08");
    let (result, read) = read_counted(zip, &Limits::default());
    assert_eq!(result.unwrap().count(PartKind::Template), 1);
    assert!(read < LOCAL_LAYOUT_READ_LIMIT, "read {read} bytes");
}

#[test]
fn an_unsafe_entry_name_is_refused_before_any_inventory_diagnostic() {
    for name in [
        "",
        "/outside.txt",
        "objects//file.xml",
        "objects/./file.xml",
        "../planted-entry-name.txt",
        "C:/file.xml",
        "objects/file:private.xml",
        r"objects\file.xml",
        "objects/bad\0name.xml",
    ] {
        let bytes = TwbxBuilder::new()
            .file("template/template.xml", TEMPLATE_XML)
            .file(name, "x")
            .build();
        for error in [
            read_bytes(bytes.clone()).unwrap_err(),
            read_inventory(Cursor::new(bytes), "synthetic.accdt", &Limits::default()).unwrap_err(),
        ] {
            assert!(matches!(error, Error::UnsafeEntryName));
            assert!(!error.to_string().contains("planted-entry-name"));
            assert!(!format!("{error:?}").contains("planted-entry-name"));
        }
    }
}

#[test]
fn an_unsafe_directory_is_not_skipped() {
    let bytes = TwbxBuilder::new()
        .file("template/template.xml", TEMPLATE_XML)
        .directory("objects//")
        .build();
    assert!(matches!(read_bytes(bytes), Err(Error::UnsafeEntryName)));
}

#[test]
fn a_backslash_is_refused_instead_of_rewritten() {
    let bytes = TwbxBuilder::new()
        .file("template\\template.xml", TEMPLATE_XML)
        .build();
    assert!(matches!(read_bytes(bytes), Err(Error::UnsafeEntryName)));
}

#[test]
fn duplicate_entry_names_are_refused_in_either_order() {
    let entries = [("record-a.txt", "a"), ("record-b.txt", "bb")];
    for order in [entries, [entries[1], entries[0]]] {
        let builder = order.into_iter().fold(
            TwbxBuilder::new().file("template/template.xml", TEMPLATE_XML),
            |builder, (name, data)| builder.file(name, data),
        );
        let mut bytes = builder.build();
        // The builder forbids duplicates, so rename the second label in both ZIP headers.
        let alias = b"record-b.txt";
        let positions: Vec<_> = bytes
            .windows(alias.len())
            .enumerate()
            .filter_map(|(offset, window)| (window == alias).then_some(offset))
            .collect();
        assert_eq!(positions.len(), 2);
        for offset in positions {
            bytes[offset..offset + alias.len()].copy_from_slice(b"record-a.txt");
        }
        let error = read_bytes(bytes).unwrap_err();
        assert!(matches!(error, Error::DuplicateEntryName));
        assert!(!error.to_string().contains("record-a.txt"));
        assert!(!format!("{error:?}").contains("record-a.txt"));
    }
}

#[test]
fn names_that_match_after_zip_decoding_are_refused_without_echoing_them() {
    let template = || TwbxBuilder::new().file("template/template.xml", TEMPLATE_XML);
    for (mut bytes, placeholder, legacy) in [
        (
            template()
                .file("synthetic-é.txt", "one")
                .file("synthetic-X.txt", "two")
                .build(),
            b"synthetic-X.txt".as_slice(),
            b"synthetic-\x82.txt".as_slice(),
        ),
        (
            template()
                .directory("synthetic-é/")
                .directory("synthetic-X/")
                .build(),
            b"synthetic-X/".as_slice(),
            b"synthetic-\x82/".as_slice(),
        ),
    ] {
        let positions: Vec<_> = bytes
            .windows(placeholder.len())
            .enumerate()
            .filter_map(|(offset, window)| (window == placeholder).then_some(offset))
            .collect();
        assert_eq!(positions.len(), 2);
        for offset in positions {
            // The ASCII name has no UTF-8 flag. Write its CP437 spelling in both headers.
            bytes[offset..offset + placeholder.len()].copy_from_slice(legacy);
        }
        let error = read_bytes(bytes).unwrap_err();
        assert!(matches!(error, Error::DuplicateEntryName), "{error:?}");
        assert!(!format!("{error} {error:?}").contains("synthetic-é"));
    }
}

#[test]
fn a_file_and_a_directory_with_the_same_stem_are_distinct_records() {
    let package = read_bytes(
        TwbxBuilder::new()
            .file("template/template.xml", TEMPLATE_XML)
            .file("synthetic-é", "one")
            .directory("synthetic-é/")
            .build(),
    )
    .unwrap();
    assert_eq!(package.parts.len(), 2);
    assert_eq!(package.parts[0].name.as_str(), "synthetic-é");
}

#[test]
fn directory_records_that_declare_content_are_refused() {
    let bytes = TwbxBuilder::new()
        .file("template/template.xml", TEMPLATE_XML)
        .file("planted-directory/", "not empty")
        .build();
    let error = read_bytes(bytes).unwrap_err();
    assert!(matches!(error, Error::DirectoryWithContent));
    assert!(!error.to_string().contains("planted-directory"));
    assert!(!format!("{error:?}").contains("planted-directory"));
}

#[test]
fn a_comment_means_the_end_record_is_not_the_last_22_bytes() {
    let mut zip = plain_zip32();
    let length = zip.len();
    zip[length - 2] = 1;
    zip.push(b'!');
    assert_layout_refusal(
        zip,
        &Limits::default(),
        "the archive has no final ZIP end record",
        32 + 22,
    );

    let mut zip = plain_zip32();
    let length = zip.len();
    zip[length - 2] = 1;
    assert_layout_refusal(
        zip,
        &Limits::default(),
        "the ZIP end record declares an archive comment",
        32 + 22,
    );
}

#[test]
fn a_one_byte_gap_between_the_directory_and_end_record_is_refused() {
    let mut zip = plain_zip32();
    zip.insert(zip.len() - 22, 0);
    assert_layout_refusal(
        zip,
        &Limits::default(),
        "the central directory does not end at the ZIP end record",
        32 + 22,
    );
}

#[test]
fn the_reader_does_not_fall_back_to_an_earlier_end_record() {
    let zip = plain_zip32();
    let last_record = &zip[zip.len() - 22..];
    let limits = Limits::default();

    let with_duplicate_end = [&zip[..], last_record].concat();
    assert_layout_refusal(
        with_duplicate_end,
        &limits,
        "the central directory does not end at the ZIP end record",
        32 + 22,
    );

    let mut conflicting_end = last_record.to_vec();
    conflicting_end[8..12].copy_from_slice(&[2, 0, 2, 0]);
    conflicting_end[16..20].copy_from_slice(&0_u32.to_le_bytes());
    let with_conflicting_end = [&zip[..], &conflicting_end].concat();
    assert_layout_refusal(
        with_conflicting_end,
        &limits,
        "the central directory does not end at the ZIP end record",
        32 + 22,
    );
}

#[test]
fn each_zip64_sentinel_is_refused_without_reading_zip64_records() {
    let limits = Limits::default();
    for field in [8..12, 12..16, 16..20] {
        let mut zip = plain_zip32();
        let end = zip.len() - 22;
        zip[end..][field].fill(0xff);
        assert_layout_refusal(
            zip,
            &limits,
            "ZIP64 template packages are not supported",
            32 + 22,
        );
    }
}

#[test]
fn the_end_record_must_describe_one_nonempty_disk() {
    let limits = Limits::default();
    for field in [4, 6, 8] {
        let mut zip = plain_zip32();
        let end = zip.len() - 22;
        zip[end + field] = 2;
        assert_layout_refusal(
            zip,
            &limits,
            "the ZIP end record does not describe one disk",
            32 + 22,
        );
    }
    // An empty ZIP is refused by the entry-count rule, not reported as a non-template ZIP.
    assert_layout_refusal(
        TwbxBuilder::new().build(),
        &limits,
        "the ZIP end record declares no entries",
        22 + 22,
    );
}

#[test]
fn the_directory_byte_limit_allows_the_boundary_and_refuses_one_more_byte() {
    let template = TwbxBuilder::new().file("template/template.xml", TEMPLATE_XML);
    let zip = template.clone().file("a", "").build();
    let limits = Limits {
        max_directory_bytes: (zip.len() - 22 - directory_offset(&zip)) as u64,
        ..Limits::default()
    };
    let (result, _) = read_counted(zip, &limits);
    assert_eq!(result.unwrap().parts.len(), 2);

    assert_layout_refusal(
        template.file("ab", "").build(),
        &limits,
        "the central directory exceeds its byte limit",
        32 + 22,
    );
}

#[test]
fn directory_retention_exhausts_the_byte_budget_before_opening_the_zip() {
    let zip = plain_zip32();
    let directory_bytes = (zip.len() - 22 - directory_offset(&zip)) as u64;
    let limit = 16 * directory_bytes - 1;
    let limits = Limits {
        max_kept_bytes: limit,
        ..Limits::default()
    };
    let (result, read) = read_counted(zip, &limits);
    assert!(matches!(result, Err(Error::Budget(Spent::Bytes { limit: spent })) if spent == limit));
    assert_eq!(read, 32 + 22);
}

#[test]
fn the_directory_walk_must_begin_at_a_header_and_cover_the_declared_extent() {
    let limits = Limits::default();
    let mut zip = plain_zip32();
    let offset = directory_offset(&zip);
    zip[offset] = 0;
    assert_layout_refusal(
        zip,
        &limits,
        "the central directory contains an invalid header",
        32 + 22 + 46,
    );

    for (delta, reason, variable_bytes) in [
        (-1, "the central directory contains unlisted bytes", 20),
        (1, "a central record extends beyond the directory", 0),
    ] {
        let mut zip = plain_zip32();
        let offset = directory_offset(&zip);
        let name_length = &mut zip[offset + 28..offset + 30];
        #[expect(clippy::disallowed_methods, reason = "synthetic ZIP field width")]
        let length = u16::from_le_bytes(name_length.try_into().unwrap());
        name_length.copy_from_slice(&length.checked_add_signed(delta).unwrap().to_le_bytes());
        assert_layout_refusal(zip, &limits, reason, 32 + 22 + 46 + variable_bytes);
    }
}

#[test]
fn the_directory_walk_charges_each_fixed_read_before_hashing() {
    let limits = Limits {
        max_steps: 1,
        ..Limits::default()
    };
    let (result, read) = read_counted(plain_zip32(), &limits);
    assert!(matches!(
        result,
        Err(Error::Budget(rfm_access::Spent::Steps { limit: 1 }))
    ));
    assert_eq!(read, 32 + 22 + 46);
}

#[test]
fn the_directory_walk_reads_and_charges_all_114_bytes_with_one_seek() {
    let zip = TwbxBuilder::new()
        .file("a", "")
        .file("template/template.xml", TEMPLATE_XML)
        .build();
    assert_eq!(zip.len() - 22 - directory_offset(&zip), 114);
    // The charge for the second name exhausts the budget, before the digest.
    let limits = Limits {
        max_steps: 5,
        ..Limits::default()
    };
    let (result, read, seeks) = read_and_seek_counted(zip, &limits);
    assert!(matches!(
        result,
        Err(Error::Budget(rfm_access::Spent::Steps { limit: 5 }))
    ));
    assert_eq!(read, 32 + 22 + 114);
    assert_eq!(seeks, 2 + 1); // Get the length, read the end record, then walk the directory.
}

#[test]
fn the_entry_limit_applies_before_the_digest_and_library_open() {
    let builder = TwbxBuilder::new()
        .file("template/template.xml", TEMPLATE_XML)
        .file("a", "");
    let limits = Limits {
        max_entries: 2,
        ..Limits::default()
    };
    let package = read(Cursor::new(builder.build()), "synthetic.accdt", &limits).unwrap();
    assert_eq!(package.parts.len(), 2);

    let (result, read) = read_counted(builder.file("b", "").build(), &limits);
    let error = result.unwrap_err();
    assert!(
        matches!(error, Error::TooManyEntries { count: 3, limit: 2 }),
        "{error:?}"
    );
    assert_eq!(read, 32 + 22);
}

#[test]
fn an_over_limit_package_reads_at_most_the_head() {
    let body = TwbxBuilder::new()
        .file("template/template.xml", TEMPLATE_XML)
        .build();
    let max_package_bytes = body.len() as u64 - 1;
    let limits = Limits {
        max_package_bytes,
        ..Limits::default()
    };
    let (result, read) = read_counted(body, &limits);
    let error = result.unwrap_err();
    assert!(matches!(error, Error::PackageTooLarge { limit } if limit == max_package_bytes));
    assert_eq!(read, 32);
}

#[test]
fn a_missing_file_is_an_error_that_names_it() {
    let error = rfm_access::open("no-such-folder/none.accdt").unwrap_err();
    assert!(matches!(error, Error::Open { .. }), "{error:?}");
    assert!(error.to_string().contains("none.accdt"));
}

#[test]
fn reading_twice_gives_the_same_package() {
    let bytes = template_package().build();
    assert_eq!(
        read_bytes(bytes.clone()).unwrap(),
        read_bytes(bytes).unwrap()
    );
}
