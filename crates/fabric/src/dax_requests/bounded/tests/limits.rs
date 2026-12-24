use std::sync::atomic::{AtomicUsize, Ordering};

use super::{
    ipc::{self, Batch, Buffer, Kind},
    *,
};

fn result(body: &[u8], reason: Option<&str>) -> Result<BoundedTable, BoundedFailure> {
    let server = FakeServer::start(vec![Reply::status(200).bytes(body)]);
    let tx = transport(&server, HttpClient::new(Arc::new(StaticTokens)));
    let mut observed = None;
    let result = tx.bounded_table_reporting("q", deadline(), |error| {
        observed = Some(error);
        Incomplete
    });
    assert_eq!(server.requests().len(), 1);
    assert_eq!(observed, reason.map(|s| ArrowError::Malformed(s.into())));
    result
}

fn sized(cols: usize, rows: usize, kind: Kind, entries: Option<usize>) -> Vec<u8> {
    let mut fields = (0..cols).map(|i| format!("column{i}")).collect::<Vec<_>>();
    if entries.is_some() {
        fields[0] = "dict".into();
    }
    let mut body = ipc::schema(
        &fields
            .iter()
            .enumerate()
            .map(|(i, name)| (name.as_str(), kind, i == 0 && entries.is_some()))
            .collect::<Vec<_>>(),
    );
    let value_width = if matches!(kind, Kind::Decimal) { 16 } else { 8 };
    let mut data = vec![ipc::raw([vec![], vec![0; rows * value_width]]); cols];
    if let Some(entries) = entries {
        body.extend(ipc::batch(
            entries,
            &[ipc::raw([vec![], vec![0; entries * value_width]])],
            Batch::Dictionary,
        ));
        data[0] = ipc::raw([vec![], vec![0; rows * 4]]);
    }
    body.extend(ipc::batch(rows, &data, Batch::Record));
    body.extend(ipc::EOS);
    body
}

#[test]
fn streams_are_bounded_on_the_wire() {
    // Both statement recordings have the same 976-byte first stream, with its EOS.
    let data = recorded("statements-two");
    let (first, _) = data.split_at(976);
    assert!(first.ends_with(&ipc::EOS));
    assert_eq!(
        result(first, None).unwrap().table.rows,
        [vec![DaxValue::Int64(1), DaxValue::String("one".into())]]
    );
    assert_eq!(result(&recorded("refusal"), None).unwrap_err(), Refused);
    let statements = recorded("statements-refusal");
    assert_eq!(result(&statements[976..], None).unwrap_err(), Refused);
    assert_eq!(
        result(&statements, Some("too many streams")).unwrap_err(),
        Incomplete
    );
    assert_eq!(result(&data, None).unwrap_err(), Incomplete);
}

#[test]
fn a_complete_stream_does_not_hide_unframed_data_or_an_extra_end_marker() {
    let data = ipc::typed();
    for (trailer, reason) in [
        (&[0][..], "the body ends inside a message"),
        (&ipc::EOS[..], "an end of stream before a schema"),
    ] {
        let _ = result(&[&data, trailer].concat(), Some(reason));
    }
}

#[test]
fn column_and_row_limits_apply_before_reading_values() {
    for (columns, reason) in [(127, None), (128, None), (129, Some("too many columns"))] {
        let answer = result(&sized(columns, 1, Kind::Int, None), reason);
        if reason.is_none() {
            assert_eq!(answer.unwrap().table.fields.len(), columns);
        } else {
            assert_eq!(answer.unwrap_err(), Incomplete);
        }
    }
    for (rows, reason) in [
        (9_999, None),
        (10_000, None),
        (10_001, Some("too many rows or dictionary entries")),
    ] {
        let answer = result(&sized(1, rows, Kind::Int, None), reason);
        let dictionary = result(&sized(1, 1, Kind::Int, Some(rows)), reason);
        if reason.is_none() {
            assert_eq!(answer.unwrap().table.rows.len(), rows);
            assert_eq!(dictionary.unwrap().table.rows, [vec![DaxValue::Int64(0)]]);
        } else {
            assert_eq!(answer.unwrap_err(), Incomplete);
            assert_eq!(dictionary.unwrap_err(), Incomplete);
        }
    }
}

#[test]
fn declared_rows_and_inflation_are_rejected_before_touching_payloads() {
    for (rows, values, reason) in [
        (
            10_001,
            Buffer::Raw(vec![]),
            "too many rows or dictionary entries",
        ),
        (
            1,
            Buffer::Frame((64i64 * 1024 * 1024 + 1).to_le_bytes().to_vec()),
            "too many inflated or allocated bytes",
        ),
    ] {
        let body = [
            ipc::schema(&[("x", Kind::Int, false)]),
            ipc::batch(
                rows,
                &[(0, vec![Buffer::Raw(vec![]), values])],
                Batch::Record,
            ),
            ipc::EOS.to_vec(),
        ]
        .concat();
        let _ = result(&body, Some(reason));
    }
}

#[test]
fn a_shared_dictionary_requires_equal_value_kinds_not_equal_index_widths() {
    let body = |scale| {
        [
            ipc::dictionary_schema(&[
                (
                    "a",
                    Kind::ScaledDecimal {
                        precision: 19,
                        scale: 2,
                    },
                    Some((0, 8)),
                ),
                (
                    "b",
                    Kind::ScaledDecimal {
                        precision: 19,
                        scale,
                    },
                    Some((0, 16)),
                ),
            ]),
            ipc::batch(
                1,
                &[ipc::raw([vec![], 1234i128.to_le_bytes().to_vec()])],
                Batch::Dictionary,
            ),
            ipc::batch(
                1,
                &[ipc::raw([vec![], vec![0]]), ipc::raw([vec![], vec![0, 0]])],
                Batch::Record,
            ),
            ipc::EOS.to_vec(),
        ]
        .concat()
    };
    let expected = vec![vec![DaxValue::Decimal("12.34".into()); 2]];
    assert_eq!(result(&body(2), None).unwrap().table.rows, expected);
    assert_eq!(
        crate::arrow::read_streams(&body(4)).unwrap()[0].rows,
        expected
    );
    let _ = result(
        &body(4),
        Some("a dictionary ID with incompatible value kinds"),
    );
}

#[test]
fn a_delta_dictionary_requires_its_base() {
    let schema = ipc::schema(&[("x", Kind::Int, true)]);
    let dictionary = |value: i64, delta| {
        ipc::batch(
            1,
            &[ipc::raw([vec![], value.to_le_bytes().to_vec()])],
            Batch::DictionaryId { id: 0, delta },
        )
    };
    let record = |indices: &[i32]| {
        ipc::batch(
            indices.len(),
            &[ipc::raw([
                vec![],
                indices.iter().flat_map(|i| i.to_le_bytes()).collect(),
            ])],
            Batch::Record,
        )
    };
    let base_and_delta = [
        schema.clone(),
        dictionary(7, false),
        dictionary(11, true),
        record(&[0, 1]),
        ipc::EOS.to_vec(),
    ]
    .concat();
    assert_eq!(
        result(&base_and_delta, None).unwrap().table.rows,
        [vec![DaxValue::Int64(7)], vec![DaxValue::Int64(11)]]
    );
    let delta_only = [
        schema,
        dictionary(11, true),
        record(&[0]),
        ipc::EOS.to_vec(),
    ]
    .concat();
    assert_eq!(
        crate::arrow::read_streams(&delta_only).unwrap()[0].rows,
        [vec![DaxValue::Int64(11)]]
    );
    let _ = result(&delta_only, Some("a delta dictionary without a base"));
}

#[test]
fn the_row_limit_counts_ordered_rows_across_record_batches() {
    let batch = |start: i64, n| {
        ipc::batch(
            n,
            &[ipc::raw([
                vec![],
                (start..start + n as i64)
                    .flat_map(i64::to_le_bytes)
                    .collect(),
            ])],
            Batch::Record,
        )
    };
    for (n, reason) in [
        (5000, None),
        (5001, Some("too many rows or dictionary entries")),
    ] {
        let body = [
            ipc::schema(&[("x", Kind::Int, false)]),
            batch(0, 5000),
            batch(5000, n),
            ipc::EOS.to_vec(),
        ]
        .concat();
        let answer = result(&body, reason);
        if reason.is_none() {
            let rows = answer.unwrap().table.rows;
            assert_eq!(rows.len(), 10_000);
            assert!(
                rows.iter()
                    .enumerate()
                    .all(|(i, r)| r.as_slice() == [DaxValue::Int64(i as i64)])
            );
        }
    }
}

#[test]
fn dictionary_and_record_batches_share_the_wire_limit() {
    let dict = ipc::batch(
        1,
        &[ipc::raw([vec![], 37i64.to_le_bytes().to_vec()])],
        Batch::Dictionary,
    );
    let row = ipc::batch(1, &[ipc::raw([vec![], vec![0; 4]])], Batch::Record);
    for (batches, reason) in [(255, None), (256, None), (257, Some("too many batches"))] {
        let mut body = ipc::schema(&[("x", Kind::Int, true)]);
        for _ in 1..batches {
            body.extend(&dict);
        }
        body.extend(&row);
        body.extend(ipc::EOS);
        let answer = result(&body, reason);
        if reason.is_none() {
            assert_eq!(answer.unwrap().table.rows, [vec![DaxValue::Int64(37)]]);
        } else {
            assert_eq!(answer.unwrap_err(), Incomplete);
        }
    }
}

#[test]
fn cell_limit_is_reachable_before_allocation_for_narrow_cells() {
    for (entries, reason) in [(99, None), (100, None), (101, Some("too many cells"))] {
        let answer = result(&sized(100, 4_999, Kind::Int, Some(entries)), reason);
        if reason.is_none() {
            let rows = answer.unwrap().table.rows;
            assert_eq!((rows.len(), rows[0].len()), (4_999, 100));
        } else {
            assert_eq!(answer.unwrap_err(), Incomplete);
        }
    }
    assert_eq!(
        result(
            &sized(100, 3_000, Kind::Decimal, None),
            Some("too many inflated or allocated bytes")
        )
        .unwrap_err(),
        Incomplete
    );
}

#[test]
fn lz4_inflation_and_value_allocations_share_the_exact_wire_budget() {
    // One one-character field, one row and three buffers cost 610 bytes before inflation.
    // The string is charged for its LZ4 output, its decoded value, and its copy into the row.
    let text = (64 * 1024 * 1024 - 610) / 3;
    for (len, bitmap, reason) in [
        (text - 1, 2, None),
        (text, 0, None),
        (text, 1, Some("too many inflated or allocated bytes")),
    ] {
        let mut body = ipc::schema(&[("x", Kind::Text, false)]);
        let validity = if bitmap == 0 {
            Buffer::Raw(vec![])
        } else {
            Buffer::Repeated(255, bitmap)
        };
        let offsets = Buffer::Raw([0i32, len as i32].map(i32::to_le_bytes).concat());
        body.extend(ipc::batch(
            1,
            &[(0, vec![validity, offsets, Buffer::Repeated(b'x', len)])],
            Batch::Record,
        ));
        body.extend(ipc::EOS);
        assert!(body.len() < BODY);
        let answer = result(&body, reason);
        if reason.is_none() {
            let rows = answer.unwrap().table.rows;
            assert!(
                matches!(&rows[0][0], DaxValue::String(s) if s.len() == len && s.bytes().all(|b| b == b'x'))
            );
        } else {
            assert_eq!(answer.unwrap_err(), Incomplete);
        }
    }
}

#[test]
fn decoding_uses_the_caller_deadline_after_the_http_body_arrives() {
    struct DecodeClock {
        at: Instant,
        jump: Duration,
        reads: AtomicUsize,
    }

    impl Clock for DecodeClock {
        fn now(&self) -> Instant {
            // Advance during IPC processing; the error below identifies the decoder's clock.
            if self.reads.fetch_add(1, Ordering::Relaxed) < 9 {
                self.at
            } else {
                self.at + self.jump
            }
        }
        fn sleep(&self, _: Duration) {
            panic!("no retries")
        }
        fn wall(&self) -> std::time::SystemTime {
            std::time::UNIX_EPOCH
        }
    }
    for millis in [999, 1_000, 1_001] {
        let server = FakeServer::start(vec![Reply::status(200).bytes(&ipc::typed())]);
        let at = Instant::now();
        let clock = Arc::new(DecodeClock {
            at,
            jump: Duration::from_millis(millis),
            reads: AtomicUsize::new(0),
        });
        let tx = transport(
            &server,
            HttpClient::new(Arc::new(StaticTokens)).with_clock(clock),
        );
        let mut diagnostic = None;
        let answer = tx.bounded_table_reporting("q", at + Duration::from_secs(1), |error| {
            diagnostic = Some(error);
            Incomplete
        });
        assert_eq!(server.requests().len(), 1);
        assert_eq!(answer.is_ok(), millis == 999);
        if millis >= 1_000 {
            assert_eq!(
                diagnostic,
                Some(ArrowError::Malformed(
                    "the decoding deadline elapsed".into()
                ))
            );
        }
    }
}

#[test]
fn a_stalled_http_body_is_incomplete_not_an_engine_failure() {
    let server = FakeServer::start(vec![Reply::stalled_body(&ipc::typed())]);
    let tx = transport(&server, HttpClient::new(Arc::new(StaticTokens)));
    let start = Instant::now();
    assert_eq!(
        tx.bounded_table("q", start + Duration::from_millis(300))
            .unwrap_err(),
        Incomplete
    );
    assert!(start.elapsed() < Duration::from_secs(3));
    assert_eq!(server.requests_at_least(1).len(), 1);
}
