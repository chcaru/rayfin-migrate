//! Synthetic Access template packages (`.accdt`), for tests of the Access reader and of the
//! command line. Every name and value in them is invented.
//!
//! A template package is a zip archive with parts for the objects of a database.
//! [`template_package`] builds a small package by hand; [`fixture`] rebuilds one of the
//! packages saved by Access from synthetic databases.

use std::path::PathBuf;
use std::{fmt::Write as _, fs};

use serde::Deserialize;
use sha2::{Digest as _, Sha256};

use crate::{Fixture, TwbxBuilder};

#[derive(Deserialize)]
struct PartSpec {
    name: String,
    bytes: usize,
    #[serde(default)]
    binary: bool,
    #[serde(default)]
    stored: bool,
    encoding: Option<Encoding>,
    bom: Option<bool>,
    newline: Option<Newline>,
    #[serde(default, rename = "lfLines")]
    lf_lines: Vec<usize>,
}

#[derive(Deserialize)]
enum Encoding {
    #[serde(rename = "utf-8")]
    Utf8,
    #[serde(rename = "utf-16le")]
    Utf16Le,
    #[serde(rename = "utf-16be")]
    Utf16Be,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Newline {
    Crlf,
    Lf,
    None,
}

fn fixture_dir(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("fixtures")
        .join("access")
        .join(name)
}

/// Rebuilds the named synthetic Access package in its `parts.json` order.
///
/// The manifest specifies the original encoding, byte order mark and line endings for each
/// text part. Binary resources without `stored: true` are replaced with zero bytes of the stated
/// length.
///
/// # Panics
///
/// Panics if the fixture does not exist or a manifest or part cannot be read as specified.
#[must_use]
pub fn fixture(name: &str) -> TwbxBuilder {
    let dir = fixture_dir(name);
    let manifest = fs::read(dir.join("parts.json"))
        .unwrap_or_else(|error| panic!("cannot read Access fixture {name:?} manifest: {error}"));
    let parts: Vec<PartSpec> = serde_json::from_slice(&manifest)
        .unwrap_or_else(|error| panic!("invalid Access fixture {name:?} manifest: {error}"));
    let mut builder = TwbxBuilder::new();
    for part in parts {
        let bytes = if part.binary && part.stored {
            fs::read(dir.join(&part.name)).unwrap_or_else(|error| {
                panic!(
                    "cannot read binary part {:?} in Access fixture {name:?}: {error}",
                    part.name
                )
            })
        } else if part.binary {
            vec![0; part.bytes]
        } else {
            let (Some(encoding), Some(bom), Some(newline)) =
                (part.encoding, part.bom, part.newline)
            else {
                panic!(
                    "no text format for part {:?} in Access fixture {name:?}",
                    part.name
                );
            };
            let text = fs::read_to_string(dir.join(&part.name)).unwrap_or_else(|error| {
                panic!(
                    "cannot read part {:?} in Access fixture {name:?}: {error}",
                    part.name
                )
            });
            restore_text(&text, encoding, bom, newline, &part.lf_lines)
        };
        builder = builder.file(part.name, bytes);
    }
    builder
}

/// Assembles a named synthetic bundle for the engine-free reader. The rebuilt ZIP has
/// placeholder binary resources, so only the package's length and digest change.
///
/// # Panics
///
/// Panics if the synthetic oracle or its payloads cannot be read or assembled.
#[must_use]
pub fn bundle(name: &str) -> Fixture {
    let package = fixture(name).build();
    let fixture = Fixture::new("package.accdt", &package);
    let source = fixture_dir(name).join("oracle");
    let destination = fixture.dir().join("oracle");
    let oracle = fs::read_to_string(source.join("oracle.json"))
        .unwrap_or_else(|error| panic!("cannot read Access oracle for {name:?}: {error}"));
    let (head, rest) = oracle
        .split_once("\n  \"package\": {\n")
        .unwrap_or_else(|| panic!("Access oracle for {name:?} has no package identity"));
    let (_, tail) = rest
        .split_once("\n  },\n")
        .unwrap_or_else(|| panic!("Access oracle for {name:?} has no package identity end"));
    let mut digest = String::with_capacity(64);
    for byte in Sha256::digest(&package) {
        write!(digest, "{byte:02x}")
            .unwrap_or_else(|error| panic!("cannot write an Access package digest: {error}"));
    }
    let oracle = format!(
        "{head}\n  \"package\": {{\n    \"bytes\": {},\n    \"sha256\": \"{digest}\"\n  }},\n{tail}",
        package.len(),
    );
    fs::create_dir(&destination)
        .unwrap_or_else(|error| panic!("cannot create destination oracle for {name:?}: {error}"));
    fs::write(destination.join("oracle.json"), oracle)
        .unwrap_or_else(|error| panic!("cannot write Access oracle for {name:?}: {error}"));
    for kind in ["tables", "queries"] {
        let dir = source.join(kind);
        if !dir.exists() {
            continue;
        }
        let to = destination.join(kind);
        fs::create_dir(&to)
            .unwrap_or_else(|error| panic!("cannot create {kind} for {name:?}: {error}"));
        for entry in fs::read_dir(dir)
            .unwrap_or_else(|error| panic!("cannot list {kind} for {name:?}: {error}"))
        {
            let entry = entry.unwrap_or_else(|error| {
                panic!("cannot read entry in {kind} for {name:?}: {error}")
            });
            fs::copy(entry.path(), to.join(entry.file_name())).unwrap_or_else(|error| {
                panic!("cannot copy payload in {kind} for {name:?}: {error}")
            });
        }
    }
    fixture
}

fn restore_text(
    text: &str,
    encoding: Encoding,
    bom: bool,
    newline: Newline,
    lf_lines: &[usize],
) -> Vec<u8> {
    let text = text.replace('\r', "");
    let text = match newline {
        Newline::Crlf if lf_lines.is_empty() => text.replace('\n', "\r\n"),
        Newline::Crlf => {
            let mut restored = String::with_capacity(text.len());
            for (index, line) in text.split_inclusive('\n').enumerate() {
                if let Some(body) = line.strip_suffix('\n')
                    && lf_lines.binary_search(&(index + 1)).is_err()
                {
                    restored.push_str(body);
                    restored.push_str("\r\n");
                } else {
                    restored.push_str(line);
                }
            }
            restored
        }
        Newline::Lf | Newline::None => text,
    };
    match encoding {
        Encoding::Utf8 if bom => [b"\xef\xbb\xbf", text.as_bytes()].concat(),
        Encoding::Utf8 => text.into_bytes(),
        Encoding::Utf16Le => {
            let mut bytes = if bom { vec![0xff, 0xfe] } else { Vec::new() };
            bytes.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
            bytes
        }
        Encoding::Utf16Be => {
            let mut bytes = if bom { vec![0xfe, 0xff] } else { Vec::new() };
            bytes.extend(text.encode_utf16().flat_map(u16::to_be_bytes));
            bytes
        }
    }
}

/// The content of `template/template.xml`, the part every template package has.
pub const TEMPLATE_XML: &str = concat!(
    r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#,
    r#"<Template xmlns="http://schemas.microsoft.com/office/access/2005/04/template/start">"#,
    "<TemplateFormat>2</TemplateFormat><RequiredAccessVersion>14</RequiredAccessVersion>",
    "</Template>"
);

/// A small synthetic package with a linked table and a query supplied by the test.
#[must_use]
pub fn connection_package(query: &str, data_source: &str) -> TwbxBuilder {
    const OBJECTS: &str = "template/database/objects";
    let mut package = TwbxBuilder::new()
        .file("template/template.xml", TEMPLATE_XML)
        .file(format!("{OBJECTS}/queryRemote.txt"), query)
        .file(
            format!("{OBJECTS}/linkDepot.axl"),
            format!(
                r#"<LinkedTable xmlns="http://schemas.microsoft.com/office/accessservices/2009/11/application"><ForeignName>Depot</ForeignName><DataSourceName>{data_source}</DataSourceName></LinkedTable>"#
            ),
        );
    for (part, file, kind, name) in [
        ("queryRemote", "queryRemote.txt", "Query", "Remote"),
        ("linkDepot", "linkDepot.axl", "Link", "Depot"),
    ] {
        package = package
            .file(
                format!("{OBJECTS}/_rels/{file}.rels"),
                format!(
                    r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="Metadata" Type="http://schemas.microsoft.com/office/access/2005/04/template/object-metadata" Target="properties/{part}_Metadata.xml"/></Relationships>"#
                ),
            )
            .file(
                format!("{OBJECTS}/properties/{part}_Metadata.xml"),
                format!(
                    r#"<AccessObject xmlns="http://schemas.microsoft.com/office/access/2005/04/template/object-metadata"><Type>{kind}</Type><Name>{name}</Name></AccessObject>"#
                ),
            );
    }
    package
}

/// A small synthetic package: two tables of which one has rows, a linked table, a data macro,
/// two queries, one form, one report, one macro and one module, with the parts Access writes
/// around them. Returned as an archive builder (the one packaged workbooks are built with), so
/// that a test can add or replace parts before writing it.
#[must_use]
pub fn template_package() -> TwbxBuilder {
    const OBJECTS: &str = "template/database/objects";
    let schema = |table: &str| {
        format!(
            concat!(
                r#"<?xml version="1.0" encoding="UTF-8"?>"#,
                r#"<xsd:schema xmlns:xsd="http://www.w3.org/2001/XMLSchema" "#,
                r#"xmlns:od="urn:schemas-microsoft-com:officedata">"#,
                r#"<xsd:element name="{table}"/></xsd:schema>"#
            ),
            table = table
        )
    };
    TwbxBuilder::new()
        .file(
            "[Content_Types].xml",
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types/>"#,
        )
        .file("_rels/.rels", "<Relationships/>")
        .file("docProps/core.xml", "<coreProperties/>")
        .file("template/template.xml", TEMPLATE_XML)
        .file("template/_rels/template.xml.rels", "<Relationships/>")
        .file("template/database/relationships.xml", "<dataroot/>")
        .file("template/database/navpane.xml", "<dataroot/>")
        .file("template/database/databaseProperties.xml", "<dataroot/>")
        .file("template/database/vbaReferences.xml", "<dataroot/>")
        .file("template/database/resources/Res1.thmx", vec![0_u8; 8])
        .directory(format!("{OBJECTS}/"))
        .file(format!("{OBJECTS}/tableShelf.xsd"), schema("Shelf"))
        .file(format!("{OBJECTS}/tableItem.xsd"), schema("Item"))
        .file(
            format!("{OBJECTS}/sampleData/tableShelf.xml"),
            "<root><dataroot><Shelf><ShelfId>1</ShelfId></Shelf></dataroot></root>",
        )
        .file(format!("{OBJECTS}/linkDepot.axl"), "<LinkedTable/>")
        .file(
            format!("{OBJECTS}/dataMacros/datamacrosShelf.axl"),
            "<DataMacros/>",
        )
        .file(
            format!("{OBJECTS}/queryItemsPerShelf.txt"),
            "dbMemo \"SQL\" =\"SELECT Label FROM Shelf;\"\n",
        )
        .file(
            format!("{OBJECTS}/queryItemsOver.txt"),
            "dbMemo \"SQL\" =\"SELECT Title FROM Item;\"\n",
        )
        .file(
            format!("{OBJECTS}/formItemDetail.txt"),
            "Version =21\nBegin Form\nEnd\n",
        )
        .file(
            format!("{OBJECTS}/reportItemsByShelf.txt"),
            "Version =21\nBegin Report\nEnd\n",
        )
        .file(
            format!("{OBJECTS}/macroShowSaved.txt"),
            "Version =196611\nBegin\nEnd\n",
        )
        .file(format!("{OBJECTS}/moduleHelpers.txt"), "Option Explicit\n")
        .file(
            format!("{OBJECTS}/properties/formItemDetail_Metadata.xml"),
            "<Metadata/>",
        )
        .file(
            format!("{OBJECTS}/_rels/tableShelf.xsd.rels"),
            "<Relationships/>",
        )
}

#[cfg(test)]
mod tests {
    use std::io::{Cursor, Read as _};

    use zip::ZipArchive;

    use super::*;

    #[test]
    fn restores_crlf_and_the_utf8_mark_without_duplicating_carriage_returns() {
        assert_eq!(
            restore_text("one\r\ntwo\n", Encoding::Utf8, true, Newline::Crlf, &[]),
            b"\xef\xbb\xbfone\r\ntwo\r\n"
        );
    }

    #[test]
    fn restores_bare_line_feeds_inside_a_crlf_part() {
        assert_eq!(
            restore_text(
                "one\ntwo\nthree",
                Encoding::Utf8,
                false,
                Newline::Crlf,
                &[2]
            ),
            b"one\r\ntwo\nthree"
        );
    }

    #[test]
    fn restores_little_endian_text_with_or_without_a_mark() {
        assert_eq!(
            restore_text("£\n", Encoding::Utf16Le, true, Newline::Crlf, &[]),
            b"\xff\xfe\xa3\x00\r\x00\n\x00"
        );
        assert_eq!(
            restore_text("£", Encoding::Utf16Le, false, Newline::None, &[]),
            b"\xa3\x00"
        );
    }

    #[test]
    fn substitutes_zero_bytes_for_an_unstored_binary_resource() {
        let mut archive = ZipArchive::new(Cursor::new(fixture("synthetic1").build())).unwrap();
        let mut resource = Vec::new();
        archive
            .by_name("template/database/resources/Res1.thmx")
            .unwrap()
            .read_to_end(&mut resource)
            .unwrap();
        assert_eq!(resource, vec![0; 3428]);
    }

    #[test]
    fn restores_a_stored_binary_resource_byte_for_byte() {
        let mut archive = ZipArchive::new(Cursor::new(fixture("synthetic7").build())).unwrap();
        let mut resource = Vec::new();
        archive
            .by_name("template/database/resources/Res1.png")
            .unwrap()
            .read_to_end(&mut resource)
            .unwrap();
        assert_eq!(
            resource.as_slice(),
            include_bytes!("../fixtures/access/synthetic7/template/database/resources/Res1.png")
                .as_slice()
        );
    }
}
