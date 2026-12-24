use std::sync::Arc;

use super::*;
use crate::http::{Clock, HttpClient, RetryPolicy};
use crate::quota::RequestQuota;
use crate::testing::{FakeClock, FakeServer, Reply, StaticTokens};
use crate::{EnvTokenProvider, PowerBiClient};

#[allow(
    dead_code,
    reason = "The transport suite uses only the bounded IPC fixtures"
)]
#[path = "../../../tests/fixtures/bounded/ipc.rs"]
mod ipc;

mod readiness;

fn transport(server: &FakeServer, http: HttpClient) -> ExecuteDaxQueriesTransport {
    ExecuteDaxQueriesTransport::new(
        PowerBiClient::with_base_url(http, &server.url("/v1.0/myorg")),
        "workspace",
        "model",
    )
}

fn deadline() -> Instant {
    Instant::now() + Duration::from_secs(30)
}

fn recorded(sample: &str) -> Vec<u8> {
    use crate::encoding::base64_decode;
    base64_decode(match sample {
        "refusal" => include_str!("../../../../../packages/kit/testdata/refusal.arrow.b64"),
        "statements-refusal" => {
            include_str!("../../../../../packages/kit/testdata/statements-refusal.arrow.b64")
        }
        "statements-two" => {
            include_str!("../../../../../packages/kit/testdata/statements-two.arrow.b64")
        }
        _ => panic!("unknown sample"),
    })
    .unwrap()
}

#[test]
#[rustfmt::skip]
fn checked_replies_require_one_complete_table_or_a_terminal_refusal() {
    let data = ipc::typed();
    let refusal = recorded("refusal");
    let error = &refusal[448..];
    for (status, body, expected) in [
        (206, data.clone(), Incomplete),
        (200, [&data[..], &data].concat(), Incomplete),
        (200, error.to_vec(), Refused),
        (200, [&data[..], error].concat(), Refused),
        (200, [error, error].concat(), Incomplete),
        (429, vec![], NotRun),
    ] {
        let server = FakeServer::start(vec![
            Reply::status(status).header("Retry-After", "1").bytes(&body),
            Reply::status(200).bytes(&data),
        ]);
        let clock = Arc::new(FakeClock::new());
        let tx = transport(&server, HttpClient::new(Arc::new(StaticTokens)).with_clock(clock.clone()));
        assert_eq!(tx.bounded_table_checked("q", clock.now() + Duration::from_secs(60), |_| true)
            .unwrap().unwrap_err(), expected, "HTTP {status}, {} bytes", body.len());
        assert_eq!(server.requests().len(), 1);
    }
}

#[test]
fn a_recorded_dictionary_lz4_refusal_is_an_engine_failure() {
    let server = FakeServer::start(vec![Reply::status(200).bytes(&recorded("refusal"))]);
    let tx = transport(&server, HttpClient::new(Arc::new(StaticTokens)));
    assert_eq!(tx.bounded_table("q", deadline()).unwrap_err(), Refused);
}

#[test]
fn date64_preserves_both_midnight_and_time_of_day_over_http() {
    let server = FakeServer::start(vec![Reply::status(200).bytes(&ipc::typed())]);
    let tx = transport(&server, HttpClient::new(Arc::new(StaticTokens)));
    let result = tx.bounded_table("q", deadline()).unwrap();
    assert_eq!(
        result.date32_columns,
        [false, false, false, true, false, false]
    );
    assert_eq!(
        result.table.rows[0][4],
        DaxValue::DateTime("1969-12-31T23:59:59.999".into())
    );
    assert_eq!(
        result.table.rows[1][4],
        DaxValue::DateTime("1970-01-01T00:00:00".into())
    );
}

#[test]
fn compressed_int8_dictionaries_keep_decimal_date64_and_blanks() {
    use ipc::{Batch, Buffer, Kind};
    let decimal = Kind::ScaledDecimal {
        precision: 19,
        scale: 4,
    };
    let indices = (1, vec![ipc::lz4_stored(&[1]), ipc::lz4_stored(&[0, 1])]);
    let body = [
        ipc::dictionary_schema(&[
            ("Decimal", decimal, Some((1, 8))),
            ("Clock", Kind::Date64, Some((2, 8))),
        ]),
        ipc::batch(
            1,
            &[(
                0,
                vec![
                    Buffer::Raw(vec![]),
                    ipc::lz4_stored(&1234567890123456789i128.to_le_bytes()),
                ],
            )],
            Batch::DictionaryId {
                id: 1,
                delta: false,
            },
        ),
        ipc::batch(
            1,
            &[(
                0,
                vec![Buffer::Raw(vec![]), ipc::lz4_stored(&(-1i64).to_le_bytes())],
            )],
            Batch::DictionaryId {
                id: 2,
                delta: false,
            },
        ),
        ipc::batch(2, &[indices.clone(), indices], Batch::Record),
        ipc::EOS.to_vec(),
    ]
    .concat();
    let server = FakeServer::start(vec![Reply::status(200).bytes(&body)]);
    let result = transport(&server, HttpClient::new(Arc::new(StaticTokens)))
        .bounded_table("q", deadline())
        .unwrap();
    assert_eq!(
        fields(&result.table),
        [("Decimal", DaxType::Decimal), ("Clock", DaxType::DateTime)]
    );
    assert_eq!(result.date32_columns, [false, false]);
    assert_eq!(
        result.table.rows,
        [
            vec![
                DaxValue::Decimal("123456789012345.6789".into()),
                DaxValue::DateTime("1969-12-31T23:59:59.999".into())
            ],
            vec![DaxValue::Blank, DaxValue::Blank],
        ]
    );
}

fn fields(table: &ArrowTable) -> Vec<(&str, DaxType)> {
    table
        .fields
        .iter()
        .map(|f| (f.name.as_str(), f.data_type))
        .collect()
}

mod limits;

#[test]
fn complete_lookalikes_are_not_the_measured_refusal() {
    let mut reply = recorded("refusal");
    let code = b"3241804130";
    let offsets = reply
        .windows(code.len())
        .enumerate()
        .filter_map(|(i, part)| (part == code).then_some(i))
        .collect::<Vec<_>>();
    assert_eq!(offsets, [2139]);
    reply[offsets[0]] = b'4';
    let server = FakeServer::start(vec![Reply::status(200).bytes(&reply)]);
    let tx = transport(&server, HttpClient::new(Arc::new(StaticTokens)));
    assert_eq!(tx.bounded_table("q", deadline()).unwrap_err(), Incomplete);
}

#[test]
fn a_refusal_requires_one_primary_error_of_the_measured_type() {
    let measured = crate::arrow::read_streams(&recorded("refusal"))
        .unwrap()
        .pop()
        .unwrap();
    assert_eq!(terminal_error(&measured), Some(Refused));
    let mut renamed = measured.clone();
    renamed.fields[5].name = "Position".into();
    assert_eq!(terminal_error(&renamed), Some(Incomplete), "schema");
    for (column, value) in [
        (1, DaxValue::String(" \t".into())),
        (2, DaxValue::String(" \t".into())),
        (3, DaxValue::Int64(2)),
        (4, DaxValue::Boolean(false)),
        (5, DaxValue::Blank),
    ] {
        let mut table = measured.clone();
        table.rows[0][column] = value;
        assert_eq!(terminal_error(&table), Some(Incomplete), "column {column}");
    }
    let mut table = measured;
    table.rows.push(table.rows[0].clone());
    assert_eq!(terminal_error(&table), Some(Incomplete), "two rows");
}

#[test]
fn a_terminal_refusal_can_follow_data_but_not_another_error() {
    let refusal = recorded("refusal");
    let error = &refusal[448..];
    let data = recorded("statements-two");
    for (body, expected) in [
        (error.to_vec(), Refused),
        ([error, error].concat(), Incomplete),
        ([&data[..976], error].concat(), Refused),
    ] {
        let server = FakeServer::start(vec![Reply::status(200).bytes(&body)]);
        let tx = transport(&server, HttpClient::new(Arc::new(StaticTokens)));
        assert_eq!(tx.bounded_table("q", deadline()).unwrap_err(), expected);
    }
}

#[test]
fn arrow_transcript_zero_rows_and_terminal_errors() {
    let data = ipc::typed();
    let refusal = recorded("refusal");
    let schema = 8 + u32::from_le_bytes(data[4..8].try_into().unwrap()) as usize;
    let zero = [&data[..schema], &ipc::EOS].concat();
    let recorded_empty = &refusal[..448];
    assert!(recorded_empty.ends_with(&ipc::EOS));
    let mut replies = vec![
        Reply::status(200).bytes(&data),
        Reply::status(200).bytes(&zero),
        Reply::status(200).bytes(recorded_empty),
    ];
    let malformed = [
        ipc::schema(&[("ErrorCode", ipc::Kind::Text, false)]),
        ipc::EOS.to_vec(),
    ]
    .concat();
    let statements = recorded("statements-refusal");
    let cases = [
        (200, &data[..data.len() - 8], Incomplete),
        (200, &data[..data.len() - 1], Incomplete),
        (206, data.as_slice(), Incomplete),
        (200, &malformed, Incomplete),
        (200, &statements, Incomplete),
        (200, &refusal[..refusal.len() - 8], Incomplete),
        (200, refusal.as_slice(), Refused),
        (401, b"", NotRun),
        (403, b"", NotRun),
        (429, b"", NotRun),
    ];
    replies.extend(cases.iter().map(|(status, data, _)| {
        Reply::status(*status)
            .bytes(data)
            .header("Retry-After", "90")
    }));
    let server = FakeServer::start(replies);
    let tx = transport(&server, HttpClient::new(Arc::new(StaticTokens)));
    let text = "EVALUATE ROW(\"as sent\", 1)\n";
    let table = tx.bounded_table(text, deadline()).unwrap();
    assert_eq!(
        table.table.rows[0][1],
        DaxValue::Decimal("9007199254740993.0001".into())
    );
    assert_eq!(table.table.rows[1][1], DaxValue::Blank);
    assert_eq!(table.table.rows[0][2], DaxValue::String(String::new()));
    let empty = tx.bounded_table(text, deadline()).unwrap();
    assert_eq!(
        fields(&empty.table),
        [
            ("[group0]", DaxType::Int64),
            ("[value0]", DaxType::Decimal),
            ("Text", DaxType::String),
            ("Day", DaxType::DateTime),
            ("Wall clock", DaxType::DateTime),
            ("Real", DaxType::Double)
        ]
    );
    assert_eq!(
        empty.date32_columns,
        [false, false, false, true, false, false]
    );
    assert!(empty.table.rows.is_empty());
    let empty = tx.bounded_table(text, deadline()).unwrap();
    assert_eq!(fields(&empty.table), [("[x]", DaxType::Int64)]);
    assert!(empty.table.rows.is_empty());
    assert!(empty.table.complete);
    for (_, _, expected) in cases {
        assert_eq!(tx.bounded_table(text, deadline()).unwrap_err(), expected);
    }
    let calls = server.requests();
    assert_eq!(calls.len(), 3 + cases.len());
    for call in calls {
        assert_eq!(call.method, "POST");
        assert_eq!(
            call.target,
            "/v1.0/myorg/groups/workspace/datasets/model/executeDaxQueries"
        );
        assert_eq!(
            call.header("accept"),
            Some("application/vnd.apache.arrow.stream")
        );
        assert_eq!(call.body_json(), serde_json::json!({"query":text}));
    }
}

#[test]
fn no_result_on_missing_token_refused_connection_or_exhausted_service_retry() {
    assert_eq!(
        NotRun.to_string(),
        "no result: sign-in, throttling, transport or service failure"
    );
    let server = FakeServer::start(vec![]);
    let missing = HttpClient::new(Arc::new(EnvTokenProvider::with_lookup(|_| None)));
    assert_eq!(
        transport(&server, missing)
            .bounded_table("q", deadline())
            .unwrap_err(),
        NotRun
    );
    assert!(server.requests().is_empty());

    let retry = RetryPolicy {
        max_retries: 1,
        ..RetryPolicy::default()
    };
    let clock = Arc::new(FakeClock::new());
    let http = || {
        HttpClient::new(Arc::new(StaticTokens))
            .with_clock(clock.clone())
            .with_retry(retry)
    };
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/v1.0/myorg", port.local_addr().unwrap());
    drop(port);
    let no_retry = http().with_retry(RetryPolicy {
        max_retries: 0,
        ..retry
    });
    let tx = ExecuteDaxQueriesTransport::new(
        PowerBiClient::with_base_url(no_retry, &url),
        "workspace",
        "model",
    );
    assert_eq!(
        tx.bounded_table("q", clock.now() + Duration::from_secs(5))
            .unwrap_err(),
        NotRun
    );

    let server = FakeServer::start(vec![Reply::status(503), Reply::status(503)]);
    let tx = transport(&server, http());
    assert_eq!(
        tx.bounded_table("q", clock.now() + Duration::from_secs(3))
            .unwrap_err(),
        NotRun
    );
    assert_eq!(server.requests_at_least(2).len(), 2);
}

#[test]
fn ingress_is_opt_in_and_checked_at_the_exact_boundary() {
    let mut replies = Vec::new();
    let data = ipc::typed();
    for size in [BODY - 8, BODY, BODY + 8, BODY + 8] {
        let mut data = data.clone();
        let metadata = u32::from_le_bytes(data[4..8].try_into().unwrap()) as usize;
        let padding = size - data.len();
        data[4..8].copy_from_slice(&((metadata + padding) as u32).to_le_bytes());
        data.splice(8 + metadata..8 + metadata, vec![0; padding]);
        assert_eq!(data.len(), size);
        assert_eq!((metadata + padding) % 8, 0);
        replies.push(Reply::status(200).bytes(&data));
    }
    let server = FakeServer::start(replies);
    let tx = transport(&server, HttpClient::new(Arc::new(StaticTokens)));
    for _ in 0..2 {
        assert_eq!(
            tx.bounded_table("q", deadline()).unwrap().table.rows.len(),
            2
        );
    }
    assert_eq!(
        tx.bounded_table_reporting("q", deadline(), |_| panic!(
            "decoder reached above ingress cap"
        ))
        .unwrap_err(),
        Incomplete
    );
    assert_eq!(tx.streams("q").unwrap()[0].rows.len(), 2);
}

#[test]
fn retry_charges_the_first_body_against_the_same_ingress_allowance() {
    let data = ipc::typed();
    for total in [BODY - 1, BODY, BODY + 1] {
        let server = FakeServer::start(vec![
            Reply::status(429)
                .header("Retry-After", "1")
                .bytes(&vec![b'x'; total - data.len()]),
            Reply::status(200).bytes(&data),
        ]);
        let clock = Arc::new(FakeClock::new());
        let tx = transport(
            &server,
            HttpClient::new(Arc::new(StaticTokens)).with_clock(clock.clone()),
        );
        let result = tx.bounded_table_reporting("q", clock.now() + Duration::from_secs(30), |_| {
            panic!("decoder rejected a valid IPC reply")
        });
        let sends = server.requests_at_least(2).len();
        assert_eq!(sends, 2, "{total} bytes: {result:?}");
        if total > BODY {
            assert_eq!(result.unwrap_err(), Incomplete);
        } else {
            assert_eq!(result.unwrap().table.rows[0][0], DaxValue::Int64(0));
        }
    }
}

#[test]
fn request_and_caller_deadlines_include_retry_and_quota_wait() {
    for (seconds, expected, calls) in [(29, true, 2), (30, false, 1), (31, false, 1)] {
        let server = FakeServer::start(vec![
            Reply::status(429).header("Retry-After", &seconds.to_string()),
            Reply::status(200).bytes(&ipc::typed()),
        ]);
        let clock = Arc::new(FakeClock::new());
        let tx = transport(
            &server,
            HttpClient::new(Arc::new(StaticTokens)).with_clock(clock.clone()),
        );
        assert_eq!(
            tx.bounded_table("q", clock.now() + Duration::from_secs(60))
                .is_ok(),
            expected
        );
        assert_eq!(server.requests().len(), calls);
    }
    let server = FakeServer::start(vec![]);
    let clock = Arc::new(FakeClock::new());
    let quota = Arc::new(RequestQuota::new(1));
    quota.acquire(clock.as_ref());
    let client = PowerBiClient::with_base_url(
        HttpClient::new(Arc::new(StaticTokens)).with_clock(clock.clone()),
        &server.url("/v1.0/myorg"),
    )
    .with_quota(quota);
    let tx = ExecuteDaxQueriesTransport::new(client, "workspace", "model");
    assert_eq!(
        tx.bounded_table("q", clock.now() + Duration::from_secs(2))
            .unwrap_err(),
        Incomplete
    );
    assert!(clock.sleeps().is_empty());
    assert!(server.requests().is_empty());
}
