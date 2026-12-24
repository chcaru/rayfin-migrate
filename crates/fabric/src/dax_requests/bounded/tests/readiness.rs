use super::{FakeClock, ipc::*};
use crate::arrow::{ArrowError, read_bounded};
use crate::dax_requests::bounded::readiness::ready_table;
use crate::http::{Clock, ReadFailure};
use std::time::Duration;

fn reason(bytes: &[u8], text: &str) {
    let clock = FakeClock::new();
    let result = read_bounded(bytes, &clock, clock.now() + Duration::from_secs(30));
    assert!(
        matches!(&result, Err(ArrowError::Malformed(message)) if message == text),
        "expected {text}, got {:?}",
        result.err()
    );
}

#[test]
fn calendar_on_the_new_read_path_rejects_year_zero_only() {
    let clock = FakeClock::new();
    for (millis, expected) in [
        (-62_167_219_200_000i64, None),
        (-62_135_596_800_000, Some("0001-01-01T00:00:00")),
        (253_402_300_799_999, Some("9999-12-31T23:59:59.999")),
        (253_402_300_800_000, None),
    ] {
        let bytes = [
            schema(&[("d", Kind::Date64, false)]),
            batch(
                1,
                &[raw([vec![], millis.to_le_bytes().to_vec()])],
                Batch::Record,
            ),
            EOS.to_vec(),
        ]
        .concat();
        let deadline = clock.now() + Duration::from_secs(30);
        let result = ready_table(&bytes, &clock, deadline);
        if let Some(expected) = expected {
            assert_eq!(
                result.unwrap().table.rows[0][0],
                crate::dax::DaxValue::DateTime(expected.into())
            );
        } else {
            assert_eq!(result.unwrap_err(), ReadFailure::Incomplete.into());
        }
    }
}

#[test]
fn strict_dictionary_budget_is_cumulative() {
    let start = schema(&[("k", Kind::Int, true)]);
    let dictionary = |n, delta| {
        batch(
            n,
            &[raw([vec![], vec![0; n * 8]])],
            Batch::DictionaryId { id: 0, delta },
        )
    };
    let base = dictionary(5_000, false);
    let clock = FakeClock::new();
    let deadline = clock.now() + Duration::from_secs(30);
    assert!(
        read_bounded(
            &[
                start.clone(),
                base.clone(),
                dictionary(5_000, true),
                EOS.to_vec()
            ]
            .concat(),
            &clock,
            deadline
        )
        .is_ok()
    );
    reason(
        &[start, base, dictionary(5_001, true), EOS.to_vec()].concat(),
        "too many rows or dictionary entries",
    );
}

#[test]
fn strict_schema_boundary_and_shape() {
    let schema = |kind| schema(&[("c", kind, false)]);
    let start = schema(Kind::Int);
    reason(
        &[start.clone(), start, EOS.to_vec()].concat(),
        "a schema with a body or before end of stream",
    );
    reason(
        &[super::ipc::schema(&[]), EOS.to_vec()].concat(),
        "an empty or non-little-endian schema",
    );
    reason(
        &[
            schema(Kind::ScaledDecimal {
                precision: 38,
                scale: 39,
            }),
            EOS.to_vec(),
        ]
        .concat(),
        "a decimal scale above Decimal128 precision",
    );
}

#[test]
fn strict_batch_counts_validity_and_width() {
    let start = schema(&[("x", Kind::Int, false)]);
    let data = vec![vec![], vec![0; 8]];
    let extra = |n| {
        raw(data
            .iter()
            .cloned()
            .chain(std::iter::repeat_n(vec![0; 8], n)))
    };
    let err = |columns: &[Column], text| {
        reason(
            &[
                start.clone(),
                batch(1, columns, Batch::Record),
                EOS.to_vec(),
            ]
            .concat(),
            text,
        )
    };
    err(
        &[raw(data.clone()), raw(data.clone())],
        "batch metadata does not fit the flat schema",
    );
    err(&[extra(2)], "batch metadata does not fit the flat schema");
    err(&[extra(1)], "extra buffers after the last column");
    err(
        &[(1, raw([vec![0], vec![0; 7]]).1)],
        "a value buffer shorter than its column",
    );
    err(&[(2, raw(data.clone()).1)], "invalid null count");
    err(
        &[raw([vec![0], data[1].clone()])],
        "invalid validity buffer",
    );
}
