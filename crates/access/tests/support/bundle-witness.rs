use std::{fs::File, io::BufReader};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use roxmltree::Node;

use crate::bundle::{Cell, FindingDetail, Limits, RowSource, ValueType, visit_payload, visit_rows};
use crate::working::{String, Vec};
use crate::{PartKind, names, open_archive, xml};

const DIFFERENCES: [&str; 7] = [
    "single",
    "double",
    "dateTime",
    "embeddedNull",
    "unpairedSurrogate",
    "nonFinite",
    "emptyBinary",
];
type Counts = [usize; DIFFERENCES.len()];

fn decimal(value: &str) -> &str {
    value
        .split_once('.')
        .map_or(value, |_| value.trim_end_matches('0').trim_end_matches('.'))
}

fn binary_value(bytes: &[u8], value: &str) -> bool {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut text = value
        .bytes()
        .filter(|b| !matches!(b, b' ' | b'\t' | b'\r' | b'\n'));
    bytes.chunks(3).all(|raw| {
        let a = raw[0];
        let b = raw.get(1).copied().unwrap_or(0);
        let c = raw.get(2).copied().unwrap_or(0);
        [
            ALPHABET[usize::from(a >> 2)],
            ALPHABET[usize::from(((a & 3) << 4) | (b >> 4))],
            if raw.len() > 1 {
                ALPHABET[usize::from(((b & 15) << 2) | (c >> 6))]
            } else {
                b'='
            },
            if raw.len() > 2 {
                ALPHABET[usize::from(c & 63)]
            } else {
                b'='
            },
        ]
        .into_iter()
        .all(|byte| text.next() == Some(byte))
    }) && text.next().is_none()
}

#[expect(
    clippy::disallowed_methods,
    reason = "compare the finite package spelling with the expected rounded numeric value"
)]
fn float_value(engine: f64, package: &str, digits: usize, count: &mut Counts) -> bool {
    if !engine.is_finite() {
        count[5] += 1;
        return if engine.is_nan() {
            package == "-nan(ind)"
        } else if engine.is_sign_negative() {
            package == "-inf"
        } else {
            package == "inf"
        };
    }
    let rounded = format!("{engine:.digits$e}").parse::<f64>().unwrap();
    count[usize::from(digits == 14)] += usize::from(rounded != engine);
    package.parse::<f64>().ok() == Some(rounded)
}

fn cell_matches(kind: ValueType, cell: &Cell, value: Option<&str>, count: &mut Counts) -> bool {
    use ValueType as T;
    let Some(value) = value else {
        if matches!(cell, Cell::Binary(bytes) if bytes.is_empty()) {
            count[6] += 1;
            return true;
        }
        return *cell == Cell::Null;
    };
    match cell {
        Cell::Null => false,
        Cell::Binary(bytes) => binary_value(bytes, value),
        Cell::Text(units) => {
            let engine = String::from_utf16_lossy(units);
            match kind {
                T::Text | T::LongText => {
                    let before_nul = units.split(|unit| *unit == 0).next().unwrap();
                    count[3] += usize::from(before_nul.len() != units.len());
                    count[4] += usize::from(
                        char::decode_utf16(before_nul.iter().copied()).any(|unit| unit.is_err()),
                    );
                    String::from_utf16_lossy(before_nul) == value
                }
                T::Currency | T::Decimal => decimal(&engine) == decimal(value),
                T::DateTime => {
                    count[2] += usize::from(!engine.ends_with(".000"));
                    engine.get(..19) == Some(value)
                }
                T::Guid => value
                    .strip_prefix('{')
                    .and_then(|s| s.strip_suffix('}'))
                    .is_some_and(|s| s.eq_ignore_ascii_case(&engine)),
                T::Single => float_value(
                    f64::from(f32::from_bits(u32::from_str_radix(&engine, 16).unwrap())),
                    value,
                    6,
                    count,
                ),
                T::Double => float_value(
                    f64::from_bits(u64::from_str_radix(&engine, 16).unwrap()),
                    value,
                    14,
                    count,
                ),
                _ => engine == value,
            }
        }
    }
}

fn package_cell<'a>(input: &'a str, element: Node<'a, 'a>) -> &'a str {
    let Some(text) = element.first_child() else {
        return "";
    };
    assert!(text.is_text() && text.next_sibling().is_none());
    let raw = &input[text.range()];
    if raw.contains('\r') {
        // XML parsing folds literal CRLFs to LF, but the witness also has the original bytes.
        assert!(!raw.contains('&'));
        raw
    } else {
        text.text().unwrap()
    }
}

#[test]
fn invented_package_attachments_are_a_second_witness() {
    fn value<'a>(node: Node<'a, '_>, name: &str) -> &'a str {
        node.children()
            .find(|child| child.has_tag_name(name))
            .unwrap()
            .text()
            .unwrap()
    }

    let fixture = rfm_testkit::access::bundle("attachments");
    let limits = Limits::default();
    let bundle = visit_payload(fixture.dir(), &limits, true, |_, _, _| {}).unwrap();
    let table = &bundle.oracle.tables[0];
    let mut expected = Vec::new();
    for (i, parents) in bundle
        .attachments
        .iter()
        .filter_map(|(&(id, i), parents)| (id == table.id).then_some((i, parents)))
    {
        for parent in parents {
            for file in &parent.files {
                expected.push((
                    table.fields[i].name.clone(),
                    parent.key.clone(),
                    file.metadata.name.clone().unwrap(),
                    file.metadata.kind.clone().unwrap(),
                    file.bytes.clone(),
                ));
            }
        }
    }

    let budget = limits.package.budget();
    let file = File::open(fixture.dir().join("package.accdt")).unwrap();
    let (mut archive, package, indices) = open_archive(
        BufReader::new(file),
        "package.accdt",
        &limits.package,
        &budget,
    )
    .unwrap();
    assert_eq!(package.count(PartKind::TableRows), 1);
    let mut actual = Vec::new();
    for (part, index) in package.parts.iter().zip(indices) {
        if part.kind != PartKind::TableRows {
            continue;
        }
        let part_text = archive
            .read_text(index, limits.package.part_bytes(part.kind))
            .unwrap();
        let doc = xml::parse(part_text.as_str(), &budget).unwrap();
        let root = xml::child(&budget, doc.root_element(), "dataroot")
            .unwrap()
            .unwrap();
        for row in root.children().filter(Node::is_element) {
            let key = vec![value(row, "Id").to_owned(), value(row, "Label").to_owned()];
            for attachment in row
                .children()
                .filter(|n| n.has_tag_name("Files") || n.has_tag_name("Other"))
            {
                let raw: Vec<_> = value(attachment, "FileData")
                    .bytes()
                    .filter(|b| !b.is_ascii_whitespace())
                    .collect();
                let wrapped = STANDARD.decode(raw).unwrap();
                let [a, b, c, d, ..] = wrapped.as_slice() else {
                    panic!("invented attachment is missing its header length");
                };
                let header_bytes = u32::from_le_bytes([*a, *b, *c, *d]) as usize;
                let bytes = wrapped.get(header_bytes..).unwrap();
                actual.push((
                    attachment.tag_name().name().to_owned(),
                    key.clone(),
                    value(attachment, "FileName").to_owned(),
                    value(attachment, "FileType").to_owned(),
                    bytes.to_vec(),
                ));
            }
        }
    }
    assert_eq!(actual.len(), 7);
    actual.sort_unstable();
    expected.sort_unstable();
    assert!(
        actual == expected,
        "invented package payload and export must agree"
    );
}

#[test]
fn calculated_attachment_matches_the_invented_original() {
    let fixture = rfm_testkit::access::bundle("query-calculated");
    let bundle = visit_payload(fixture.dir(), &Limits::default(), true, |_, _, _| {}).unwrap();
    let files: Vec<_> = bundle
        .attachments
        .values()
        .flatten()
        .flat_map(|parent| &parent.files)
        .map(|file| file.bytes.as_slice())
        .collect();
    let original =
        include_bytes!("../../../testkit/fixtures/access/query-calculated/originals/note.txt");
    assert_eq!(files, [original.as_slice()]);
}

#[test]
fn synthetic_package_rows_are_a_second_witness() {
    let mut count = [0; DIFFERENCES.len()];
    let (mut tables, mut rows, mut omitted, mut omitted_rows) = (0, 0, 0, 0);
    for fixture_name in [
        "synthetic1",
        "synthetic2",
        "synthetic3",
        "synthetic4",
        "synthetic5",
        "synthetic6",
        "query-star",
    ] {
        let fixture = rfm_testkit::access::bundle(fixture_name);
        let limits = Limits::default();
        let mut engine = Vec::new();
        let bundle = visit_rows(fixture.dir(), &limits, |source, cells| {
            if let RowSource::Table { table, .. } = source {
                engine.push((table.id, cells.to_vec()));
            }
        })
        .unwrap();
        let budget = limits.package.budget();
        let file = File::open(fixture.dir().join("package.accdt")).unwrap();
        let (mut archive, package, indices) = open_archive(
            BufReader::new(file),
            "package.accdt",
            &limits.package,
            &budget,
        )
        .unwrap();
        assert_eq!(
            package.count(PartKind::TableRows),
            bundle.oracle.tables.len(),
            "{fixture_name}"
        );
        for (part, index) in package.parts.iter().zip(indices) {
            if part.kind != PartKind::TableRows {
                continue;
            }
            let part_text = archive
                .read_text(index, limits.package.part_bytes(part.kind))
                .unwrap();
            let xml_text = part_text.as_str();
            let doc = xml::parse(xml_text, &budget).unwrap();
            let root = doc.root_element();
            let schema = xml::xsd_child(&budget, root, "schema").unwrap().unwrap();
            let spelling = schema
                .descendants()
                .find_map(|node| node.attribute("ref"))
                .unwrap();
            let name = names::decode_name(&budget, spelling).unwrap();
            let table = bundle
                .oracle
                .tables
                .iter()
                .find(|table| table.name == name)
                .unwrap();
            let row_root = xml::child(&budget, root, "dataroot").unwrap().unwrap();
            let mut remaining: Vec<_> = row_root.children().filter(Node::is_element).collect();
            if table.rows.is_none() {
                assert!(bundle.oracle.findings.iter().any(|finding| matches!(
                    finding.detail, FindingDetail::NoCanonicalForm { table: id, .. } if id == table.id
                )));
                omitted += 1;
                omitted_rows += remaining.len();
                continue;
            }
            tables += 1;
            let fields: Vec<_> = table.fields.iter().filter(|field| field.in_row).collect();
            for (_, cells) in engine.iter().filter(|(id, _)| *id == table.id) {
                assert_eq!(cells.len(), fields.len());
                let matched = remaining.iter().enumerate().find_map(|(index, row)| {
                    let mut delta = [0; DIFFERENCES.len()];
                    let equal = cells.iter().zip(&fields).all(|(cell, field)| {
                        let value = row
                            .children()
                            .filter(Node::is_element)
                            .find(|child| {
                                names::decode_name(&budget, child.tag_name().name()).unwrap()
                                    == field.name
                            })
                            .map(|element| package_cell(xml_text, element));
                        cell_matches(field.value_type.unwrap(), cell, value, &mut delta)
                    });
                    equal.then_some((index, delta))
                });
                let (index, delta) = matched.unwrap_or_else(|| {
                    panic!(
                        "{fixture_name} {}: an engine row has no matching package row",
                        table.id
                    )
                });
                remaining.swap_remove(index);
                count
                    .iter_mut()
                    .zip(delta)
                    .for_each(|(total, n)| *total += n);
                rows += 1;
            }
            assert!(
                remaining.is_empty(),
                "{fixture_name} {}: unmatched package rows",
                table.id
            );
        }
    }
    assert_eq!((tables, rows, omitted, omitted_rows), (18, 61, 2, 6));
    println!(
        "Package witness: {tables} compared tables, {rows} matched rows; {omitted} tables with {omitted_rows} package rows have typed engine refusals."
    );
    for (kind, n) in DIFFERENCES.into_iter().zip(count) {
        println!("{kind}: {n}");
    }
}
