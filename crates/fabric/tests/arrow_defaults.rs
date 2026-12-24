//! Compatibility checks for the default Arrow decoder.

use rfm_fabric::{
    arrow::{ArrowError, ArrowField, ArrowTable, read_streams},
    dax::{DaxType, DaxValue},
    encoding::base64_decode,
};

#[allow(dead_code, reason = "This suite uses only the default-path fixtures")]
#[path = "fixtures/bounded/ipc.rs"]
mod ipc;

#[test]
fn default_path_preserves_recorded_schema_and_error_cells() {
    use DaxType::{Boolean, Int64, String};
    use DaxValue::{Boolean as Bool, Int64 as Num};
    let text = |s: &str| DaxValue::String(s.into());
    let table = |fields: &[(&str, DaxType)], rows| ArrowTable {
        fields: fields
            .iter()
            .map(|(name, ty)| ArrowField {
                name: (*name).into(),
                data_type: *ty,
            })
            .collect(),
        rows,
        complete: true,
    };
    let first = table(
        &[("[a]", Int64), ("[b]", String)],
        vec![vec![Num(1), text("one")]],
    );
    let empty = table(&[("[x]", Int64)], vec![]);
    let error = |message, line, end, offset, length| {
        table(
            &[
                ("ErrorCode", String),
                ("ErrorMessage", String),
                ("ErrorDescription", String),
                ("ErrorType", Int64),
                ("IsPrimaryErrorCode", Boolean),
                ("StartLine", Int64),
                ("StartColumn", Int64),
                ("EndLine", Int64),
                ("EndColumn", Int64),
                ("LineOffset", Int64),
                ("TextLength", Int64),
            ],
            vec![vec![
                text("3241804130"),
                text(message),
                text("%{ccon_errortext/}"),
                Num(1),
                Bool(true),
                Num(line),
                Num(19),
                Num(line),
                Num(end),
                Num(offset),
                Num(length),
            ]],
        )
    };
    for (sample, expected) in [
        (
            include_str!("../../../packages/kit/testdata/refusal.arrow.b64"),
            vec![
                empty.clone(),
                error(
                    "Query (1, 19) <ccon>rfm guard: refusal</ccon>",
                    1,
                    45,
                    0,
                    27,
                ),
            ],
        ),
        (
            include_str!("../../../packages/kit/testdata/statements-refusal.arrow.b64"),
            vec![
                first.clone(),
                empty,
                error(
                    "Query (2, 19) <ccon>rfm guard: second</ccon>",
                    2,
                    44,
                    33,
                    26,
                ),
            ],
        ),
        (
            include_str!("../../../packages/kit/testdata/statements-two.arrow.b64"),
            vec![
                first,
                table(&[("[c]", Int64)], vec![vec![Num(2)], vec![Num(3)]]),
            ],
        ),
    ] {
        assert_eq!(
            read_streams(&base64_decode(sample).unwrap()).unwrap(),
            expected
        );
    }
}

#[test]
fn default_path_preserves_typed_rows_including_a_stream_without_eos() {
    let text = |s: &str| DaxValue::String(s.into());
    let date = |s: &str| DaxValue::DateTime(s.into());
    let fields = [
        ("[group0]", DaxType::Int64),
        ("[value0]", DaxType::Decimal),
        ("Text", DaxType::String),
        ("Day", DaxType::DateTime),
        ("Wall clock", DaxType::DateTime),
        ("Real", DaxType::Double),
    ]
    .map(|(name, data_type)| ArrowField {
        name: name.into(),
        data_type,
    })
    .to_vec();
    let rows = vec![
        vec![
            DaxValue::Int64(0),
            DaxValue::Decimal("9007199254740993.0001".into()),
            text(""),
            date("1970-01-01T00:00:00"),
            date("1969-12-31T23:59:59.999"),
            DaxValue::Double(1.25),
        ],
        vec![
            DaxValue::Int64(1),
            DaxValue::Blank,
            text("atom"),
            date("2000-02-29T00:00:00"),
            date("1970-01-01T00:00:00"),
            DaxValue::Double(2.0),
        ],
    ];
    let data = ipc::typed();
    for (bytes, complete) in [
        (data.as_slice(), true),
        (&data[..data.len() - ipc::EOS.len()], false),
    ] {
        assert_eq!(
            read_streams(bytes).unwrap(),
            [ArrowTable {
                fields: fields.clone(),
                rows: rows.clone(),
                complete
            }]
        );
    }
}

#[test]
fn default_path_accepts_trailing_bytes_after_an_lz4_frame() {
    let ipc::Buffer::Frame(mut frame) = ipc::lz4_stored(&42i64.to_le_bytes()) else {
        unreachable!()
    };
    frame.push(0);
    let bytes = [
        ipc::schema(&[("x", ipc::Kind::Int, false)]),
        ipc::batch(
            1,
            &[(0, vec![ipc::Buffer::Raw(vec![]), ipc::Buffer::Frame(frame)])],
            ipc::Batch::Record,
        ),
        ipc::EOS.to_vec(),
    ]
    .concat();
    assert_eq!(
        read_streams(&bytes).unwrap(),
        [ArrowTable {
            fields: vec![ArrowField {
                name: "x".into(),
                data_type: DaxType::Int64
            }],
            rows: vec![vec![DaxValue::Int64(42)]],
            complete: true,
        }]
    );
}

#[test]
fn malformed_nested_offsets_keep_the_default_error() {
    for (vtable, reason) in [
        (false, "an offset outside the metadata"),
        (true, "a vtable outside the metadata"),
    ] {
        assert_eq!(
            read_streams(&ipc::broken_nested(vtable)).unwrap_err(),
            ArrowError::Malformed(reason.into())
        );
    }
}

#[test]
fn default_dictionary_reads_the_data_before_the_delta_flag() {
    let bytes = [
        ipc::schema(&[("x", ipc::Kind::Int, true)]),
        ipc::batch(1, &[ipc::raw([])], ipc::Batch::BadDelta),
        ipc::EOS.to_vec(),
    ]
    .concat();
    assert_eq!(
        read_streams(&bytes).unwrap_err(),
        ArrowError::Malformed("fewer buffers than the schema needs".into())
    );
}

#[test]
fn default_second_timestamp_retains_legacy_arithmetic() {
    let seconds = i64::MAX;
    let bytes = [
        ipc::schema(&[("x", ipc::Kind::Seconds, false)]),
        ipc::batch(
            1,
            &[ipc::raw([vec![], seconds.to_le_bytes().to_vec()])],
            ipc::Batch::Record,
        ),
        ipc::EOS.to_vec(),
    ]
    .concat();
    // This pins a legacy panic or wrap, not a valid date contract or the cause of the panic.
    let product = std::panic::catch_unwind(|| std::hint::black_box(seconds) * 1_000);
    let decoded = std::panic::catch_unwind(|| read_streams(&bytes));
    if product.is_err() {
        assert!(
            decoded.is_err(),
            "the default path panics when overflow checks are enabled"
        );
    } else {
        let tables = decoded.unwrap().unwrap();
        assert_eq!(
            tables[0].rows,
            [vec![DaxValue::DateTime("1969-12-31T23:59:59".into())]]
        );
    }
}

#[test]
fn default_rows_allocate_only_the_number_of_cells() {
    let bytes = [
        ipc::schema(&[("x", ipc::Kind::Int, false)]),
        ipc::batch(
            1,
            &[ipc::raw([vec![], 42i64.to_le_bytes().to_vec()])],
            ipc::Batch::Record,
        ),
        ipc::EOS.to_vec(),
    ]
    .concat();
    let answer = read_streams(&bytes).unwrap();
    let row = &answer[0].rows[0];
    assert_eq!(row.capacity(), row.len());
}

#[test]
fn default_lz4_reports_the_original_error_when_a_block_is_also_too_long() {
    for (block, reason) in [
        (&[0x30, b'x', b'y'][..], "cut short"),
        (
            &[0x20, b'x', b'y', 3, 0][..],
            "a match before the start of the output",
        ),
        (&[0x10, b'x', 1, 0, 0x20, b'y'][..], "cut short"),
        (
            &[0x20, b'x', b'y'][..],
            "more bytes than the buffer's length",
        ),
    ] {
        let stored = reason == "more bytes than the buffer's length";
        let frame = [
            &1i64.to_le_bytes()[..],
            &[4, 34, 77, 24, 0x60, 0x40, 0x82][..],
            &((block.len() as u32) | (u32::from(stored) << 31)).to_le_bytes(),
            block,
            &[0; 4],
        ]
        .concat();
        let ipc = [
            ipc::schema(&[("x", ipc::Kind::Int, false)]),
            ipc::batch(
                1,
                &[(0, vec![ipc::Buffer::Raw(vec![]), ipc::Buffer::Frame(frame)])],
                ipc::Batch::Record,
            ),
        ]
        .concat();
        assert_eq!(
            read_streams(&ipc).unwrap_err(),
            ArrowError::Malformed(format!("the LZ4 frame is not well formed: {reason}"))
        );
    }
}
