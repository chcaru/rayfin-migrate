use super::*;

fn json(bytes: &[u8]) -> Result<String, Error> {
    let limits = Limits::default();
    canonical_json(bytes, &Budget::new(limits), limits)
}

#[test]
fn shared_report_and_model_revision_vectors() {
    let wrapper = br#"{"datasetReference":{"byPath":{"path":"../Toy.SemanticModel"}}}"#;
    let report = Revision::from_parts([
        (
            "definition/report.json",
            br#"{"\uE000":-0,"\uD800\uDC00":0.0000001,"n":1.00}"#.as_slice(),
        ),
        ("definition.pbir", wrapper),
    ])
    .unwrap();
    assert_eq!(report.0[1].1, "{\"n\":1,\"\u{10000}\":1e-7,\"\u{E000}\":0}");
    assert_eq!(
        report.digest().unwrap(),
        "7f6e66db16f01509fe50c240ea18a71d7a0dcb7cf276792745a4683da3faa36b"
    );
    let reordered = Revision::from_parts([
        ("definition.pbir", wrapper.as_slice()),
        (
            "definition/report.json",
            br#"{"n":1,"\uD800\uDC00":1e-7,"\uE000":0}"#,
        ),
    ])
    .unwrap();
    assert!(reordered == report);
    let model = Revision::from_parts([
        (
            "definition/model.tmdl",
            b"model Toy\r\n\tculture: en-US\r\n".as_slice(),
        ),
        ("definition.pbism", br#"{"version":"4.0"}"#),
    ])
    .unwrap();
    assert_eq!(
        model.digest().unwrap(),
        "e977a8bbd76dc621472231c811520c6846acb3eb2e83a5fe911ca305d6d2b299"
    );
}

#[test]
fn canonical_decimal_never_silently_changes_the_input() {
    let raw =
        br#"[0.000001,999999999999999900000,1e21,1e-7,-0,562949953421312.2,5e-324,"\u0000\n\/"]"#;
    assert_eq!(
        json(raw).unwrap(),
        "[0.000001,999999999999999900000,1e+21,1e-7,0,562949953421312.2,5e-324,\"\\u0000\\n/\"]"
    );
    for bad in [
        "1e999",
        "1e-999",
        "9007199254740993",
        "90071992547409936",
        "-90071992547409936",
        "562949953421312.3",
        "0.100000000000000001",
    ] {
        assert_eq!(json(bad.as_bytes()), Err(Error::Content), "{bad}");
    }
}

#[test]
fn layout_precision_and_shortest_roundtrip_are_supported() {
    assert_eq!(
        json(br#"{"x":534.21404154614777,"y":-534.21404154614777}"#),
        Ok(r#"{"x":534.2140415461478,"y":-534.2140415461478}"#.to_owned())
    );
    assert_eq!(
        json(b"5.960464477539063e-8"),
        Ok("5.960464477539063e-8".to_owned())
    );
}

#[test]
fn shared_path_array_and_text_revision_vector() {
    let parts = Revision::from_parts([
        ("a.tmdl", b"model Toy \r\n\r\n".as_slice()),
        (
            "\u{ff21}.json",
            "[\"b\",\"a\",null,true,-1.5,1e21,1.25e-7,\"é\\u2028\\u007f\\u0008\\u001F\\/\"]"
                .as_bytes(),
        ),
        ("\u{10400}.json", b"{}"),
        ("B.json", b"{}"),
    ])
    .unwrap();
    assert_eq!(
        parts.digest().unwrap(),
        "05347987af766c56b39518cbd5a5f15ef00f6edde4fa1c610a8515ab163269b8"
    );
}

#[test]
fn paths_sort_as_utf16_and_reject_aliases() {
    let paths =
        Revision::from_parts([("\u{ff21}.json", b"1".as_slice()), ("\u{10400}.json", b"2")])
            .unwrap();
    assert_eq!(paths.0[0].0, "\u{10400}.json");
    for path in [
        "../x.json",
        "definition//x.json",
        "./x.json",
        "a\\x.json",
        "a/%2e.json",
        "a/NUL.json",
        "a/COM0.json",
        "a/LPT0.json",
        "a/CON .json",
        "a./x.json",
    ] {
        assert!(
            matches!(
                Revision::from_parts([(path, b"{}".as_slice())]),
                Err(Error::Path)
            ),
            "{path}"
        );
    }
    for path in ["p/x.json", "P/X.json"] {
        assert!(matches!(
            Revision::from_parts([("p/x.json", b"{}".as_slice()), (path, b"{}")]),
            Err(Error::Path)
        ));
    }
    assert!(matches!(
        Revision::from_parts([("p/ſ.json", b"{}".as_slice()), ("P/S.json", b"{}")]),
        Err(Error::Path)
    ));
}

#[test]
fn malformed_part_bytes_have_no_revision() {
    for bad in [
        br#"{"p":1,"\u0070":2}"#.as_slice(),
        b"\xff",
        b"\xEF\xBB\xBF{}",
        b"{",
    ] {
        assert_eq!(json(bad), Err(Error::Content));
    }
    for bad in [b"one\rtwo".as_slice(), b"\xEF\xBB\xBFmodel Toy", b"\xff"] {
        assert!(
            matches!(Revision::from_parts([("a.tmdl", bad)]), Err(Error::Content)),
            "{bad:?}"
        );
    }
}
