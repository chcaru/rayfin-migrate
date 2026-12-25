use super::{FakeClock, FakeServer, HttpClient, Reply, RequestQuota, StaticTokens, ipc::*};
use crate::Audience;
use crate::arrow::{ArrowError, read_bounded};
use crate::auth::{
    AccessToken,
    readiness::{Grant, ReadTokens},
};
use crate::dax::DaxValue;
use crate::dax_requests::bounded::ReadTableFailure;
use crate::dax_requests::bounded::readiness::ready_table;
use crate::http::{Clock, Method, ReadFailure, ReadSession, Request};
use std::sync::{
    Arc, OnceLock, Weak,
    atomic::{AtomicUsize, Ordering::Relaxed},
};
use std::time::{Duration, Instant};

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
        (-62_167_219_200_001i64, None),
        (-62_167_219_200_000, None),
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

fn stream(schema: Vec<u8>, batch: Vec<u8>) -> Vec<u8> {
    [schema, batch, EOS.to_vec()].concat()
}

fn row(kind: Kind, bytes: Vec<u8>) -> Vec<u8> {
    stream(
        schema(&[("x", kind, false)]),
        batch(1, &[raw([vec![], bytes])], Batch::Record),
    )
}

fn rows(bytes: &[u8]) -> Vec<Vec<DaxValue>> {
    let clock = FakeClock::new();
    ready_table(bytes, &clock, clock.now() + Duration::from_secs(30))
        .unwrap()
        .table
        .rows
}

#[test]
fn isolated_schema_and_timestamp_guards() {
    let one = batch(
        1,
        &[raw([vec![], 7i64.to_le_bytes().to_vec()])],
        Batch::Record,
    );
    for endian in [0, 1] {
        let body = stream(
            schema_endian(&[("x", Kind::Int, false)], Some(endian)),
            one.clone(),
        );
        if endian == 0 {
            assert_eq!(rows(&body), [vec![DaxValue::Int64(7)]]);
        } else {
            reason(&body, "an empty or non-little-endian schema");
        }
    }
    let day = |unit| row(Kind::DateUnit(unit), 0i32.to_le_bytes().to_vec());
    assert_eq!(
        rows(&day(0)),
        [vec![DaxValue::DateTime("1970-01-01T00:00:00".into())]]
    );
    reason(&day(2), "an unknown date unit");
    let time = |kind, value: i64| row(kind, value.to_le_bytes().to_vec());
    for (kind, value, expected) in [
        (Kind::Micros, 1000, "1970-01-01T00:00:00.001"),
        (Kind::Seconds, 253_402_300_799, "9999-12-31T23:59:59"),
    ] {
        assert_eq!(
            rows(&time(kind, value)),
            [vec![DaxValue::DateTime(expected.into())]]
        );
    }
    reason(
        &time(Kind::Micros, 1001),
        "a timestamp finer than milliseconds",
    );
    reason(&time(Kind::Seconds, i64::MAX), "a timestamp outside range");
    reason(
        &time(Kind::Seconds, 253_402_300_800),
        "a date-time outside calendar range",
    );
    let decimal = Kind::ScaledDecimal {
        precision: 38,
        scale: 38,
    };
    assert_eq!(
        rows(&row(decimal, 1i128.to_le_bytes().to_vec())),
        [vec![DaxValue::Decimal(format!("0.{}1", "0".repeat(37)))]]
    );
}

#[test]
fn isolated_batch_metadata_and_buffer_guards() {
    let schema = |fields: &[&str]| {
        schema(
            &fields
                .iter()
                .map(|name| (*name, Kind::Int, false))
                .collect::<Vec<_>>(),
        )
    };
    let col = |n: i64| raw([vec![], n.to_le_bytes().to_vec()]);
    let start = schema(&["x"]);
    assert_eq!(
        rows(&stream(start.clone(), batch(1, &[col(7)], Batch::Record))),
        [vec![DaxValue::Int64(7)]]
    );
    reason(
        &stream(start.clone(), batch(1, &[col(7), raw([])], Batch::Record)),
        "batch metadata does not fit the flat schema",
    );
    reason(
        &stream(start.clone(), batch(1, &[(1, col(7).1)], Batch::Record)),
        "invalid validity buffer",
    );
    reason(
        &stream(
            start.clone(),
            batch_layout(
                1,
                &[raw([vec![], [7i64, 9].map(i64::to_le_bytes).concat()])],
                Batch::Record,
                Some(2),
                None,
                None,
            ),
        ),
        "a column whose length is not the batch's",
    );
    let compressed = |method| {
        stream(
            start.clone(),
            batch_layout(
                1,
                &[(
                    0,
                    vec![Buffer::Raw(vec![]), lz4_stored(&7i64.to_le_bytes())],
                )],
                Batch::Record,
                None,
                Some(method),
                None,
            ),
        )
    };
    assert_eq!(rows(&compressed(0)), [vec![DaxValue::Int64(7)]]);
    reason(&compressed(1), "an unknown compression method");
    let overlap = |offset| {
        stream(
            schema(&["x", "y"]),
            batch_layout(1, &[col(7), col(9)], Batch::Record, None, None, offset),
        )
    };
    assert_eq!(
        rows(&overlap(None)),
        [vec![DaxValue::Int64(7), DaxValue::Int64(9)]]
    );
    reason(&overlap(Some(3)), "overlapping or negative buffers");
}

fn refusal(code: &str) -> Vec<u8> {
    use Kind::{Bool, Int, Text};
    let fields = [
        ("ErrorCode", Text),
        ("ErrorMessage", Text),
        ("ErrorDescription", Text),
        ("ErrorType", Int),
        ("IsPrimaryErrorCode", Bool),
        ("StartLine", Int),
        ("StartColumn", Int),
        ("EndLine", Int),
        ("EndColumn", Int),
        ("LineOffset", Int),
        ("TextLength", Int),
    ];
    let text = |s: &str| {
        raw([
            vec![],
            [0i32, i32::try_from(s.len()).unwrap()]
                .map(i32::to_le_bytes)
                .concat(),
            s.as_bytes().to_vec(),
        ])
    };
    let mut cols = vec![
        text(code),
        text("test"),
        text("invented"),
        raw([vec![], 1i64.to_le_bytes().to_vec()]),
        raw([vec![], vec![1]]),
    ];
    cols.extend((0..6).map(|_| raw([vec![], vec![0; 8]])));
    stream(
        schema(&fields.map(|(name, kind)| (name, kind, false))),
        batch(1, &cols, Batch::Record),
    )
}

const TOKEN: &str = "e30.eyJ0aWQiOiJ0Iiwib2lkIjoibyJ9.sig";
const QUERY: &str = "EVALUATE ROW(\"x\", 7)";

fn test_tokens(f: impl Fn(&dyn Clock, Instant) + Send + Sync + 'static) -> ReadTokens {
    ReadTokens::stand_in(move |_, clock, end| {
        f(clock, end);
        Ok(Grant {
            token: AccessToken::new(TOKEN),
            expires: clock.wall() + Duration::from_secs(300),
        })
    })
}

#[test]
fn readiness_query_wire_and_reply_contract() {
    use ReadFailure::{Incomplete, Status};
    let data = row(Kind::Int, 7i64.to_le_bytes().to_vec());
    let year_zero = row(Kind::Seconds, (-62_167_219_200i64).to_le_bytes().to_vec());
    let known = refusal("3241804130");
    let unknown = refusal("unrecognized");
    let dir = ReadSession::test_scratch();
    let incomplete = Some(Incomplete.into());
    let refused = Some(ReadTableFailure::Refused);
    let status_error = |status| {
        Some(
            Status {
                status,
                retry_after: None,
            }
            .into(),
        )
    };
    for (status, body, expected) in [
        (200, data.clone(), None),
        (200, [&data[..], &data].concat(), incomplete.clone()),
        (200, known.clone(), refused.clone()),
        (200, [&data[..], &known].concat(), refused),
        (200, [&year_zero[..], &known].concat(), incomplete.clone()),
        (200, [&unknown[..], &known].concat(), incomplete.clone()),
        (200, unknown, incomplete.clone()),
        (
            200,
            known[..known.len() - EOS.len()].to_vec(),
            incomplete.clone(),
        ),
        (206, data.clone(), incomplete),
        (202, data.clone(), status_error(202)),
        (503, vec![], status_error(503)),
    ] {
        let mut replies = vec![Reply::status(status).bytes(&body)];
        if status == 503 {
            replies.push(Reply::status(503));
        }
        replies.push(Reply::status(200).bytes(&data));
        let server = FakeServer::start(replies);
        let mut transport = super::transport(&server, HttpClient::new(Arc::new(StaticTokens)));
        transport.client = transport
            .client
            .with_quota(Arc::new(RequestQuota::shared_in(0, dir.path())));
        let clock = Arc::new(FakeClock::new());
        let session = ReadSession::with_test_tokens(clock, test_tokens(|_, _| {}));
        let target = "/v1.0/myorg/groups/workspace/datasets/model/executeDaxQueries";
        let result = transport.readiness_table_checked(&session, QUERY, |request| {
            request.matches_arrow_query(&server.url(target), QUERY)
        });
        assert_eq!(
            result.map(|t| t.table.table.rows),
            expected.map_or_else(|| Ok(vec![vec![DaxValue::Int64(7)]]), Err),
            "HTTP {status}, {} bytes",
            body.len()
        );
        let wire = server.requests();
        assert_eq!(wire.len(), 1);
        assert_eq!(session.counts().dax, 1, "checked query counts its send");
        assert_eq!(wire[0].method, "POST");
        assert_eq!(wire[0].target, target);
        assert_eq!(
            wire[0].header("accept"),
            Some("application/vnd.apache.arrow.stream")
        );
        assert_eq!(wire[0].header("content-type"), Some("application/json"));
        assert_eq!(wire[0].body_json(), serde_json::json!({"query": QUERY}));
        if status == 503 {
            assert!(transport.readiness_table(&session, QUERY).is_ok());
            assert_eq!(server.requests().len(), 3);
        }
    }
}

#[test]
fn ordinary_readiness_query_cannot_use_partial_http_success() {
    let data = row(Kind::Int, 7i64.to_le_bytes().to_vec());
    let replies = [200, 206].map(|status| Reply::status(status).bytes(&data));
    let server = FakeServer::start(replies.into());
    let dir = ReadSession::test_scratch();
    let mut tx = super::transport(&server, HttpClient::new(Arc::new(StaticTokens)));
    tx.client = tx
        .client
        .with_quota(Arc::new(RequestQuota::shared_in(0, dir.path())));
    let session = ReadSession::with_test_tokens(Arc::new(FakeClock::new()), test_tokens(|_, _| {}));
    let rows = |table: super::ReadTable| table.table.table.rows;
    assert_eq!(
        tx.readiness_table(&session, QUERY).map(rows),
        Ok(vec![vec![DaxValue::Int64(7)]])
    );
    assert_eq!(
        tx.readiness_table(&session, QUERY).map(rows),
        Err(ReadFailure::Incomplete.into())
    );
    assert_eq!(session.traffic(), (2, 2 * data.len() as u64));
}

#[test]
fn readiness_query_admission_and_shared_cutoffs() {
    use ReadFailure::{Binding, Deadline, NotRun};
    let data = row(Kind::Int, 7i64.to_le_bytes().to_vec());
    let server = FakeServer::handle(move |_| Reply::status(200).bytes(&data));
    let mut transport = super::transport(&server, HttpClient::new(Arc::new(StaticTokens)));
    let clock = Arc::new(FakeClock::new());
    let tokens = Arc::new(AtomicUsize::new(0));
    let seen = tokens.clone();
    let session = ReadSession::with_test_tokens(
        clock.clone(),
        test_tokens(move |_, _| {
            seen.fetch_add(1, Relaxed);
        }),
    );
    assert_eq!(
        transport.readiness_table(&session, QUERY).unwrap_err(),
        Binding.into()
    );
    let dir = ReadSession::test_scratch();
    let other_dir = ReadSession::test_scratch();
    let quota = Arc::new(RequestQuota::shared_in(0, dir.path()));
    transport.client = transport.client.with_quotas(
        Arc::new(RequestQuota::shared_in(0, other_dir.path())),
        quota.clone(),
    );
    assert_eq!(
        transport
            .readiness_table_checked(&session, QUERY, |_| false)
            .unwrap_err(),
        Binding.into()
    );
    assert_eq!(tokens.load(Relaxed), 0);
    assert!(server.requests().is_empty());

    session
        .read(&Request::new(
            Method::Get,
            server.url("/metadata"),
            Audience::PowerBi,
        ))
        .unwrap();
    for (offset, bound) in [(0, 30), (220, 20)] {
        let fresh = Arc::new(FakeClock::new());
        let session = ReadSession::with_test_tokens(fresh.clone(), test_tokens(|_, _| {}));
        fresh.sleep(Duration::from_secs(offset));
        let expected = fresh.now() + Duration::from_secs(bound);
        assert_eq!(
            transport.readiness_table(&session, QUERY).unwrap().deadline,
            expected
        );
    }
    for spent in [20, 30, 31] {
        let clock = Arc::new(FakeClock::new());
        let session = ReadSession::with_test_tokens(
            clock,
            test_tokens(move |clock, _| {
                clock.sleep(Duration::from_secs(spent));
            }),
        );
        let result = transport.readiness_table(&session, QUERY);
        assert_eq!(result.err(), (spent >= 30).then_some(Deadline.into()));
        assert_eq!(session.traffic().0, u64::from(spent < 30));
    }

    quota.pause_for(&*clock, Duration::from_secs(30));
    assert_eq!(
        transport.readiness_table(&session, QUERY).unwrap_err(),
        NotRun.into()
    );
    assert_eq!(tokens.load(Relaxed), 1);
    assert_eq!(session.traffic().0, 1);
    assert_eq!(session.counts().dax, 0, "quota prevented the query send");
    clock.sleep(Duration::from_secs(27));
    transport.readiness_table(&session, QUERY).unwrap();
    let counts = session.counts();
    assert_eq!(
        (
            counts.dax,
            counts.quota_ms,
            counts.slowest_ms,
            counts.elapsed_ms
        ),
        (1, 3_000, 3_000, 30_000),
        "quota wait and bounded query timing"
    );
}

#[test]
fn comparison_queries_share_two_repeats_apart_from_metadata() {
    let data = row(Kind::Int, 7i64.to_le_bytes().to_vec());
    let server = FakeServer::start(vec![
        Reply::status(502),
        Reply::status(200),
        Reply::status(408),
        Reply::status(503),
        Reply::status(200).bytes(&data),
        Reply::status(500),
        Reply::status(200).bytes(&data),
        Reply::status(503),
        Reply::status(200).bytes(&data),
    ]);
    let dir = ReadSession::test_scratch();
    let mut transport = super::transport(&server, HttpClient::new(Arc::new(StaticTokens)));
    transport.client = transport
        .client
        .with_quota(Arc::new(RequestQuota::shared_in(0, dir.path())));
    let clock = Arc::new(FakeClock::new());
    let session = ReadSession::with_test_tokens(clock.clone(), test_tokens(|_, _| {}));
    session
        .read(&Request::new(
            Method::Get,
            server.url("/metadata"),
            Audience::PowerBi,
        ))
        .unwrap();
    let status = |status| {
        Err(ReadFailure::Status {
            status,
            retry_after: None,
        }
        .into())
    };
    assert_eq!(
        transport.readiness_table(&session, QUERY).map(|_| ()),
        status(408),
        "408 is not eligible"
    );
    for query in ["EVALUATE ROW(\"one\", 1)", "EVALUATE ROW(\"two\", 2)"] {
        transport.readiness_table(&session, query).unwrap();
    }
    assert_eq!(
        transport.readiness_table(&session, QUERY).map(|_| ()),
        status(503),
        "a third query repeat must not be sent"
    );
    let counts = session.counts();
    assert_eq!(
        (
            counts.base,
            counts.dax,
            counts.metadata_retries,
            counts.query_retries
        ),
        (8, 6, 1, 2)
    );
    assert_eq!(clock.sleeps(), [Duration::from_secs(1); 3]);
    assert_eq!(server.requests().len(), 8);
}

#[test]
fn ordinary_bounded_arrow_retains_its_retry_policy() {
    let data = row(Kind::Int, 7i64.to_le_bytes().to_vec());
    let mut replies = vec![Reply::status(503); 3];
    replies.push(Reply::status(200).bytes(&data));
    let server = FakeServer::start(replies);
    let clock = Arc::new(FakeClock::new());
    let ordinary = super::transport(
        &server,
        HttpClient::new(Arc::new(StaticTokens)).with_clock(clock.clone()),
    );
    ordinary
        .bounded_table(QUERY, clock.now() + Duration::from_secs(30))
        .expect("ordinary Arrow still allows a third repeat");
    assert_eq!(server.requests().len(), 4);
}

struct TickClock(Instant, AtomicUsize, usize);

impl Clock for TickClock {
    fn now(&self) -> Instant {
        self.0 + Duration::from_secs(u64::from(self.1.fetch_add(1, Relaxed) >= self.2))
    }

    fn sleep(&self, _: Duration) {
        unreachable!("decoding does not sleep");
    }
}

#[test]
fn readiness_query_keeps_its_deadline_through_decode() {
    struct DecodeClock {
        ticks: TickClock,
        bytes: u64,
        session: OnceLock<Weak<ReadSession>>,
    }
    impl Clock for DecodeClock {
        fn now(&self) -> Instant {
            if self
                .session
                .get()
                .and_then(Weak::upgrade)
                .is_some_and(|session| session.traffic().1 == self.bytes)
                && self.ticks.now() > self.ticks.0
            {
                return self.ticks.0 + Duration::from_secs(31);
            }
            self.ticks.0
        }
        fn sleep(&self, _: Duration) {
            unreachable!("an admitted query does not sleep in this fixture");
        }
    }
    let start = Instant::now();
    let data = row(Kind::Int, 7i64.to_le_bytes().to_vec());
    let base = TickClock(start, AtomicUsize::new(0), usize::MAX);
    read_bounded(&data, &base, start + Duration::from_secs(30)).unwrap();
    let bytes = data.len() as u64;
    // After the last byte: next read, EOF, response acceptance, telemetry and lease cleanup.
    let cutoff = 5 + base.1.load(Relaxed);
    let clock = Arc::new(DecodeClock {
        ticks: TickClock(start, AtomicUsize::new(0), cutoff),
        bytes,
        session: OnceLock::new(),
    });
    let session = Arc::new(ReadSession::with_test_tokens(
        clock.clone(),
        test_tokens(|_, _| {}),
    ));
    assert!(clock.session.set(Arc::downgrade(&session)).is_ok());
    let server = FakeServer::start(vec![Reply::status(200).bytes(&data)]);
    let dir = ReadSession::test_scratch();
    let mut transport = super::transport(&server, HttpClient::new(Arc::new(StaticTokens)));
    transport.client = transport
        .client
        .with_quota(Arc::new(RequestQuota::shared_in(0, dir.path())));
    assert_eq!(
        transport.readiness_table(&session, QUERY).map(|_| ()),
        Err(ReadFailure::Deadline.into())
    );
    assert_eq!(session.traffic(), (1, bytes));
}

#[test]
fn readiness_classifier_checks_clock_after_decode_and_after_calendar_scan() {
    let data = row(Kind::Int, 7i64.to_le_bytes().to_vec());
    let start = Instant::now();
    for (body, extra) in [(&data[..data.len() - EOS.len()], 0), (&data[..], 1)] {
        // Measure the decoder's own clock calls independently of the two acceptance checks.
        let base = TickClock(start, AtomicUsize::new(0), usize::MAX);
        let end = start + Duration::from_secs(1);
        let decoded = read_bounded(body, &base, end);
        assert_eq!(decoded.is_ok(), extra == 1);
        let clock = TickClock(start, AtomicUsize::new(0), base.1.load(Relaxed) + extra);
        assert_eq!(
            ready_table(body, &clock, end).unwrap_err(),
            ReadFailure::Deadline.into()
        );
    }
}

#[test]
fn readiness_date32_and_timestamps_check_year_zero() {
    let clock = FakeClock::new();
    let end = clock.now() + Duration::from_secs(30);
    for (kind, zero, one) in [
        (
            Kind::Date32,
            (-719_528i32).to_le_bytes().to_vec(),
            (-719_162i32).to_le_bytes().to_vec(),
        ),
        (
            Kind::Seconds,
            (-62_167_219_200i64).to_le_bytes().to_vec(),
            (-62_135_596_800i64).to_le_bytes().to_vec(),
        ),
    ] {
        assert_eq!(
            ready_table(&row(kind, zero), &clock, end).unwrap_err(),
            ReadFailure::Incomplete.into()
        );
        assert_eq!(
            rows(&row(kind, one)),
            [vec![DaxValue::DateTime("0001-01-01T00:00:00".into())]]
        );
    }
}
