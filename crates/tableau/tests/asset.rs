//! Tests of `with_asset_reader`: streaming one packaged asset out of an archive.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test helpers may panic"
)]

use std::io::Cursor;

use rfm_tableau::{Error, Limits, with_asset_reader};
use rfm_testkit::{SYNTHETIC_SOURCE_BUILD, SYNTHETIC_VERSION, TwbxBuilder, workbook_xml};

fn package() -> Vec<u8> {
    let extract: Vec<u8> = (0..100_000_u32).map(|i| (i % 251) as u8).collect();
    TwbxBuilder::new()
        .file(
            "Book.twb",
            workbook_xml(SYNTHETIC_VERSION, SYNTHETIC_SOURCE_BUILD),
        )
        .directory("Data/")
        .file("Data\\Extracts\\a.hyper", extract)
        .file("Data/Extracts/b.hyper", b"second".to_vec())
        .build()
}

fn read_all(name: &str, limits: &Limits) -> Result<(Vec<u8>, u64, std::io::Result<()>), Error> {
    with_asset_reader(Cursor::new(package()), name, limits, |reader, size| {
        let mut bytes = Vec::new();
        let result = reader.read_to_end(&mut bytes).map(|_| ());
        (bytes, size, result)
    })
}

#[test]
fn streams_the_named_asset_with_normalized_names() {
    let (bytes, size, result) = read_all("Data/Extracts/a.hyper", &Limits::default()).unwrap();
    result.unwrap();
    assert_eq!(size, 100_000);
    assert_eq!(bytes.len(), 100_000);
    assert!(bytes.iter().enumerate().all(|(i, &b)| b == (i % 251) as u8));

    let (bytes, _, result) = read_all("Data/Extracts/b.hyper", &Limits::default()).unwrap();
    result.unwrap();
    assert_eq!(bytes, b"second");
}

#[test]
fn a_missing_asset_or_a_directory_is_an_error() {
    for name in ["Data/Extracts/c.hyper", "Data/", "Book.twb.bak"] {
        assert!(
            matches!(
                read_all(name, &Limits::default()),
                Err(Error::AssetNotFound { .. })
            ),
            "{name}"
        );
    }
}

#[test]
fn the_declared_size_is_checked_against_the_limit() {
    let limits = Limits {
        max_content_bytes: 1_000,
        ..Limits::default()
    };
    assert!(matches!(
        read_all("Data/Extracts/a.hyper", &limits),
        Err(Error::TooLarge { .. })
    ));
}

#[test]
fn a_plain_workbook_has_no_assets() {
    let xml = workbook_xml(SYNTHETIC_VERSION, SYNTHETIC_SOURCE_BUILD);
    let result = with_asset_reader(
        Cursor::new(xml.into_bytes()),
        "Data/x.hyper",
        &Limits::default(),
        |_, _| (),
    );
    assert!(matches!(result, Err(Error::UnrecognizedFormat { .. })));
}
