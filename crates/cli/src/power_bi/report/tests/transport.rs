use std::{
    io::{self, BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    sync::Arc,
    time::{Duration, Instant},
};

use rfm_fabric::{
    Audience, EnvTokenProvider, HttpClient, PowerBiClient,
    arrow::{ArrowField, ArrowTable, BoundedTable},
    dax::{DaxType, DaxValue},
    dax_requests::ExecuteDaxQueriesTransport,
};

use super::*;
use crate::power_bi::bounded;

#[path = "transport/counts.rs"]
mod counts;

#[allow(
    dead_code,
    reason = "The CLI uses only part of the shared IPC fixture builder"
)]
#[path = "../../../../../fabric/tests/fixtures/bounded/ipc.rs"]
pub(super) mod ipc;

struct Loopback {
    transport: ExecuteDaxQueriesTransport,
    revision: Revision,
}

impl QueryBoundary for Loopback {
    fn app(&mut self, r: AppRequest<'_>) -> Reply {
        let result = bounded::app(&self.transport, Instant::now() + Duration::from_secs(10), r);
        if let (Ok(data), SCALAR) = (&result, r.visual()) {
            assert_eq!(data.columns[0].name, "[value0]");
            match data.columns[0].ty {
                NativeType::Unread => {
                    assert!(matches!(data.rows[0].cells.as_slice(), [Atom::Blank]))
                }
                NativeType::F64 => assert!(
                    matches!(data.rows[0].cells.as_slice(), [Atom::Real(v)] if *v == 5197.681)
                ),
                ty => panic!("unexpected scalar type: {ty:?}"),
            }
        }
        Reply {
            revision: self.revision,
            result,
        }
    }

    fn count(&mut self, r: CountPlan<'_>) -> Reply {
        assert_eq!(r.visual(), SCALAR);
        Reply {
            revision: self.revision,
            result: Err(join::QueryFailure::NotRun),
        }
    }
}

struct RequestReader<'a>(&'a TcpStream, Instant);

impl Read for RequestReader<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let remaining = self.1.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        self.0.set_read_timeout(Some(remaining))?;
        self.0.read(buf)
    }
}

fn server(
    replies: Vec<(u16, Vec<u8>, Option<&str>)>,
) -> (ExecuteDaxQueriesTransport, impl FnOnce()) {
    let replies: Vec<_> = replies
        .into_iter()
        .map(|(status, bytes, hash)| (status, bytes, hash.map(str::to_owned)))
        .collect();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let base = format!("http://{}/v1.0/myorg", listener.local_addr().unwrap());
    let (done, end) = std::sync::mpsc::channel();
    let server = std::thread::spawn(move || {
        let total = replies.len();
        for (seen, (status, reply, hash)) in replies.into_iter().enumerate() {
            let until = Instant::now() + Duration::from_secs(5);
            let mut stream = loop {
                match listener.accept() {
                    Ok((stream, _)) => break stream,
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                        assert!(Instant::now() < until, "{} requests missing", total - seen);
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(e) => panic!("stand-in accept: {e}"),
                }
            };
            stream.set_nonblocking(false).unwrap();
            stream
                .set_write_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut reader = BufReader::new(RequestReader(&stream, until));
            let mut headers = String::new();
            while reader.read_line(&mut headers).unwrap() > 2 {}
            assert!(headers.starts_with(
                "POST /v1.0/myorg/groups/workspace/datasets/model/executeDaxQueries "
            ));
            let length = headers
                .lines()
                .find_map(|line| {
                    let (key, value) = line.split_once(':')?;
                    key.eq_ignore_ascii_case("content-length")
                        .then(|| value.trim().parse::<usize>().unwrap())
                })
                .unwrap();
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            let value: Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(value.as_object().unwrap().len(), 1);
            if let Some(hash) = hash {
                assert_eq!(
                    rfm_run::util::sha256(value["query"].as_str().unwrap().as_bytes()),
                    hash
                );
            }
            write!(
                stream,
                "HTTP/1.1 {status} Reply\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                reply.len()
            )
            .unwrap();
            stream.write_all(&reply).unwrap();
        }
        loop {
            let last = end.recv_timeout(Duration::from_millis(5));
            assert!(
                matches!(listener.accept(), Err(e) if e.kind() == io::ErrorKind::WouldBlock),
                "unexpected extra request"
            );
            if !matches!(last, Err(std::sync::mpsc::RecvTimeoutError::Timeout)) {
                break;
            }
        }
    });
    let tokens = EnvTokenProvider::with_lookup(|audience| {
        (audience == Audience::PowerBi.env_var()).then(|| "stand-in".into())
    });
    (
        ExecuteDaxQueriesTransport::new(
            PowerBiClient::with_base_url(HttpClient::new(Arc::new(tokens)), &base),
            "workspace",
            "model",
        ),
        move || {
            let _ = done.send(());
            server.join().unwrap();
        },
    )
}

#[test]
fn typed_projection_keeps_dates_wall_clock_values_and_exact_decimals() {
    let (transport, server) = server(vec![(200, ipc::typed(), None)]);
    let answer = transport
        .bounded_table("q", Instant::now() + Duration::from_secs(10))
        .unwrap();
    server();
    let data = bounded::project(answer).unwrap();
    assert_eq!(
        data.columns
            .iter()
            .map(|c| c.name.as_str())
            .collect::<Vec<_>>(),
        ["[group0]", "[value0]", "Text", "Day", "Wall clock", "Real"]
    );
    assert_eq!(data.columns[3].ty, NativeType::Date);
    assert_eq!(data.columns[4].ty, NativeType::DateTime);
    assert!(matches!(data.rows[0].band, Band::Detail));
    assert!(matches!(data.rows[0].cells.as_slice(),
        [Atom::Integer(0), Atom::Decimal { coefficient: 90071992547409930001, scale: 4 },
         Atom::Text(s), Atom::Date(d), Atom::DateTime(t), Atom::Real(v)]
        if s.is_empty() && d == "1970-01-01" && t == "1969-12-31T23:59:59.999" && *v == 1.25));
    assert!(matches!(data.rows[1].cells.as_slice(),
        [_, Atom::Blank, _, Atom::Date(d), Atom::DateTime(t), _]
        if d == "2000-02-29" && t == "1970-01-01T00:00:00"));
}

#[test]
fn projection_keeps_negative_and_zero_decimals_and_boolean_but_holds_nan() {
    let one_column = |ty, values: Vec<DaxValue>| {
        bounded::project(BoundedTable {
            table: ArrowTable {
                fields: vec![ArrowField {
                    name: "x".into(),
                    data_type: ty,
                }],
                rows: values.into_iter().map(|v| vec![v]).collect(),
                complete: true,
            },
            date32_columns: vec![false],
        })
    };
    let decimal = one_column(
        DaxType::Decimal,
        vec![
            DaxValue::Decimal("-0.1200".into()),
            DaxValue::Decimal("0.0000".into()),
        ],
    )
    .unwrap();
    assert!(matches!(
        decimal.rows[0].cells.as_slice(),
        [Atom::Decimal {
            coefficient: -12,
            scale: 2
        }]
    ));
    assert!(matches!(
        decimal.rows[1].cells.as_slice(),
        [Atom::Decimal {
            coefficient: 0,
            scale: 0
        }]
    ));
    let boolean = one_column(DaxType::Boolean, vec![DaxValue::Boolean(true)]).unwrap();
    assert_eq!(boolean.columns[0].ty, NativeType::Bool);
    assert!(matches!(
        boolean.rows[0].cells.as_slice(),
        [Atom::Boolean(true)]
    ));
    assert!(matches!(
        one_column(DaxType::Double, vec![DaxValue::Double(f64::NAN)]),
        Err(join::QueryFailure::Incomplete)
    ));
}

fn compare(boundary: &mut Loopback) -> join::ReportComparison {
    let observed = Capture::parse(CAPTURE).unwrap();
    crate::power_bi::at_entry(&fixture(), ComparisonProject::open)
        .unwrap()
        .unwrap()
        .compare(
            Evidence::Capture(&observed),
            Settings {
                no_reduction: &[(PAGE, SCALAR)],
                ..settings()
            },
            boundary,
        )
}

fn values<'a>(
    result: &'a join::ReportComparison,
    id: &str,
) -> &'a rfm_powerbi::comparison::VisualComparison {
    &result
        .pages
        .iter()
        .flat_map(|p| &p.visuals)
        .find(|v| v.id == id)
        .unwrap()
        .values
}

#[test]
fn incomplete_not_run_and_unread_replies_are_holds_through_the_join() {
    let unread = [
        ipc::schema(&[("[value0]", ipc::Kind::Null, false)]),
        ipc::batch(1, &[(1, vec![])], ipc::Batch::Record),
        ipc::EOS.to_vec(),
    ]
    .concat();
    let mut cut = ipc::typed();
    cut.truncate(cut.len() - ipc::EOS.len());
    let (transport, server) = server(vec![
        (200, unread, None),
        (200, cut, None),
        (403, vec![], None),
    ]);
    let result = compare(&mut Loopback {
        transport,
        revision: Revision::Verified,
    });
    server();
    for (id, reason) in [
        (SCALAR, Reason::UnsupportedType),
        (BAR, Reason::CompletenessUndecided),
        (LINE, Reason::QueryNotRun),
    ] {
        assert_eq!(values(&result, id).reasons, [reason], "{id}");
        assert_eq!(
            values(&result, id).outcome,
            Outcome::ProducedNotCompared,
            "{id}"
        );
    }
}

#[test]
fn exact_bound_app_ipc_and_revision_before_verdict() {
    let scalar = [
        ipc::schema(&[("[value0]", ipc::Kind::Float, false)]),
        ipc::batch(
            1,
            &[ipc::raw([vec![], 5197.681f64.to_le_bytes().to_vec()])],
            ipc::Batch::Record,
        ),
        ipc::EOS.to_vec(),
    ]
    .concat();
    let refusal = rfm_fabric::encoding::base64_decode(include_str!(
        "../../../../../../packages/kit/testdata/refusal.arrow.b64"
    ))
    .unwrap();
    for revision in [Revision::Verified, Revision::Mismatch] {
        let (transport, server) = server(vec![
            (
                200,
                scalar.clone(),
                Some("c8b396e2dac2639d7ffe4c71d8b7472fb7f759f6c31d2c77610765ad50ffadee"),
            ),
            (
                200,
                refusal.clone(),
                Some("8a2312fe967c2e2d459bd8b52d1a5ecbd2345b72a425e7a0577fb86330093543"),
            ),
            (
                200,
                refusal.clone(),
                Some("8a2312fe967c2e2d459bd8b52d1a5ecbd2345b72a425e7a0577fb86330093543"),
            ),
        ]);
        let result = compare(&mut Loopback {
            transport,
            revision,
        });
        server();
        let values = |id| values(&result, id);
        if revision == Revision::Verified {
            assert_eq!(values(SCALAR).outcome, Outcome::ProducedValuesMatched);
            for id in [BAR, LINE] {
                assert_eq!(values(id).reasons, [Reason::AppQueryRefused]);
                assert_eq!(values(id).outcome, Outcome::ProducedValuesFailed);
            }
        } else {
            for id in [SCALAR, BAR, LINE] {
                assert_eq!(values(id).reasons, [Reason::RevisionMismatch]);
                assert_eq!(values(id).outcome, Outcome::ProducedNotCompared);
            }
        }
    }
}
