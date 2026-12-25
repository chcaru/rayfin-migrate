//! Test doubles: an in-process HTTP server that plays back scripted replies, a clock that does
//! not sleep, and a static token provider.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::Error;
use crate::auth::{AccessToken, Audience, TokenProvider};
use crate::http::Clock;

/// Always returns `test-token`.
pub(crate) struct StaticTokens;

impl TokenProvider for StaticTokens {
    fn token(&self, _audience: Audience) -> Result<AccessToken, Error> {
        Ok(AccessToken::new("test-token"))
    }
}

/// A clock whose `sleep` only advances `now` and records the duration.
pub(crate) struct FakeClock {
    start: Instant,
    slept: Mutex<Vec<Duration>>,
}

impl FakeClock {
    pub(crate) fn new() -> Self {
        Self {
            start: Instant::now(),
            slept: Mutex::new(Vec::new()),
        }
    }

    pub(crate) fn sleeps(&self) -> Vec<Duration> {
        self.slept.lock().map(|s| s.clone()).unwrap_or_default()
    }
}

impl Clock for FakeClock {
    fn now(&self) -> Instant {
        self.start + self.sleeps().iter().sum::<Duration>()
    }

    fn sleep(&self, duration: Duration) {
        if let Ok(mut slept) = self.slept.lock() {
            slept.push(duration);
        }
    }

    fn wall(&self) -> std::time::SystemTime {
        std::time::UNIX_EPOCH
            + Duration::from_secs(1_800_000_000)
            + self.sleeps().iter().sum::<Duration>()
    }
}

/// One scripted reply. `{base}` in header values and UTF-8 bodies is replaced by the server's
/// base URL.
#[derive(Debug, Clone)]
pub(crate) struct Reply {
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
    hang: bool,
}

impl Reply {
    #[allow(dead_code, reason = "Used by CLI bracket tests")]
    pub(crate) fn json_body(&self) -> serde_json::Value {
        serde_json::from_slice(&self.body).expect("invented JSON reply")
    }

    #[allow(dead_code, reason = "Used by CLI bracket tests")]
    pub(crate) fn with_status(mut self, status: u16) -> Self {
        self.status = status;
        self
    }

    pub(crate) fn status(status: u16) -> Self {
        Self {
            status,
            headers: Vec::new(),
            body: Vec::new(),
            hang: false,
        }
    }

    /// No answer at all: the server reads the request, records it, and holds the connection
    /// open without sending a byte until the client closes it, which
    /// [`FakeServer::abandoned`] counts.
    pub(crate) fn never() -> Self {
        Self {
            hang: true,
            ..Self::status(0)
        }
    }

    /// Sends headers and an incomplete body, then waits for the client to abandon it.
    pub(crate) fn stalled_body(prefix: &[u8]) -> Self {
        Self {
            hang: true,
            ..Self::status(200).bytes(prefix)
        }
    }

    pub(crate) fn header(mut self, name: &str, value: &str) -> Self {
        self.headers.push((name.to_owned(), value.to_owned()));
        self
    }

    pub(crate) fn json(mut self, body: &str) -> Self {
        self.headers
            .push(("Content-Type".to_owned(), "application/json".to_owned()));
        self.body = body.as_bytes().to_vec();
        self
    }

    pub(crate) fn bytes(mut self, body: &[u8]) -> Self {
        self.body = body.to_vec();
        self
    }
}

/// A request the server received.
#[derive(Debug, Clone)]
pub(crate) struct Recorded {
    pub(crate) method: String,
    /// Path and query, as sent.
    pub(crate) target: String,
    pub(crate) headers: Vec<(String, String)>,
    pub(crate) body: Vec<u8>,
}

impl Recorded {
    pub(crate) fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    pub(crate) fn body_json(&self) -> serde_json::Value {
        serde_json::from_slice(&self.body).unwrap_or(serde_json::Value::Null)
    }
}

/// Serves the scripted replies in order, one per connection, then stops. A request beyond the
/// script gets a 599 reply.
pub(crate) struct FakeServer {
    base: String,
    requests: Arc<Mutex<Vec<Recorded>>>,
    abandoned: Arc<AtomicUsize>,
    handle: Option<JoinHandle<()>>,
}

impl FakeServer {
    #[allow(clippy::expect_used, reason = "test helper")]
    pub(crate) fn start(replies: Vec<Reply>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let base = format!("http://{}", listener.local_addr().expect("addr"));
        let requests = Arc::new(Mutex::new(Vec::new()));
        let recorded = requests.clone();
        let abandoned = Arc::new(AtomicUsize::new(0));
        let closed = abandoned.clone();
        let server_base = base.clone();
        let handle = std::thread::spawn(move || {
            for reply in replies {
                let Ok((stream, _)) = listener.accept() else {
                    return;
                };
                serve(
                    stream,
                    &mut |_| reply.clone(),
                    &server_base,
                    &recorded,
                    &closed,
                );
            }
        });
        Self {
            base,
            requests,
            abandoned,
            handle: Some(handle),
        }
    }

    /// Serves every request with `handler`'s reply to it, without end: a stateful fake service.
    #[allow(clippy::expect_used, reason = "test helper")]
    pub(crate) fn handle(mut handler: impl FnMut(&Recorded) -> Reply + Send + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let base = format!("http://{}", listener.local_addr().expect("addr"));
        let requests = Arc::new(Mutex::new(Vec::new()));
        let recorded = requests.clone();
        let abandoned = Arc::new(AtomicUsize::new(0));
        let closed = abandoned.clone();
        let server_base = base.clone();
        let handle = std::thread::spawn(move || {
            while let Ok((stream, _)) = listener.accept() {
                serve(stream, &mut handler, &server_base, &recorded, &closed);
            }
        });
        Self {
            base,
            requests,
            abandoned,
            handle: Some(handle),
        }
    }

    /// How many [`Reply::never`] connections the client has closed.
    pub(crate) fn abandoned(&self) -> usize {
        self.abandoned.load(Ordering::SeqCst)
    }

    pub(crate) fn base(&self) -> &str {
        &self.base
    }

    pub(crate) fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base)
    }

    /// The requests received so far.
    pub(crate) fn requests(&self) -> Vec<Recorded> {
        self.requests.lock().map(|r| r.clone()).unwrap_or_default()
    }

    /// The requests received, once there are at least `n` or 10 s have passed. A client that
    /// gave up on a request (its time limit) may return before the server's thread, slow to be
    /// scheduled on a loaded machine, has read and recorded it.
    pub(crate) fn requests_at_least(&self, n: usize) -> Vec<Recorded> {
        let started = std::time::Instant::now();
        loop {
            let requests = self.requests();
            if requests.len() >= n || started.elapsed() > std::time::Duration::from_secs(10) {
                return requests;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }
}

impl Drop for FakeServer {
    fn drop(&mut self) {
        // The thread exits after the last scripted reply; a test that sends fewer requests than
        // scripted leaves it blocked in accept, which is harmless, so it is not joined.
        drop(self.handle.take());
    }
}

/// A workspace as the Fabric items API keeps it (workspace `w`): live items and recoverable
/// items, both counted toward `limit`. A plain `DELETE` of an item whose type has item recovery
/// makes it recoverable, `hardDelete=true` removes it, deleting a recoverable item removes it,
/// and creating an item past the limit fails with `WorkspaceItemsLimitExceeded`.
#[derive(Debug, Default)]
pub(crate) struct FakeWorkspace {
    pub(crate) limit: usize,
    /// Live items: id, type, name.
    pub(crate) live: Vec<(String, String, String)>,
    /// Recoverable items: id, type, name.
    pub(crate) recoverable: Vec<(String, String, String)>,
    /// Refuses deletes for good with `InsufficientWorkspaceRole`, as for an identity that is not
    /// the workspace's Admin.
    pub(crate) not_admin: bool,
    /// Refuses deletes of recoverable items with `InsufficientWorkspaceRole`.
    pub(crate) cannot_write: bool,
    created: usize,
}

impl FakeWorkspace {
    pub(crate) fn new(limit: usize) -> Self {
        Self {
            limit,
            ..Self::default()
        }
    }

    pub(crate) fn serve(state: &Arc<Mutex<Self>>) -> FakeServer {
        let state = state.clone();
        FakeServer::handle(move |request| {
            state
                .lock()
                .map_or_else(|_| Reply::status(500), |mut s| s.reply(request))
        })
    }

    fn reply(&mut self, request: &Recorded) -> Reply {
        let (path, query) = request
            .target
            .split_once('?')
            .unwrap_or((request.target.as_str(), ""));
        let refused = || {
            Reply::status(403).json(
                r#"{"errorCode":"InsufficientWorkspaceRole","message":"The caller does not have sufficient permissions"}"#,
            )
        };
        let list = |items: &[(String, String, String)], expiry: bool| {
            let value: Vec<serde_json::Value> = items
                .iter()
                .map(|(id, item_type, name)| {
                    let mut item =
                        serde_json::json!({ "id": id, "type": item_type, "displayName": name });
                    if expiry {
                        item["retentionExpirationDateTime"] = "2026-12-19T00:00:00Z".into();
                    }
                    item
                })
                .collect();
            Reply::status(200).json(&serde_json::json!({ "value": value }).to_string())
        };
        let rest = path.strip_prefix("/v1/workspaces/w/").unwrap_or_default();
        match (request.method.as_str(), rest.split_once('/')) {
            ("GET", None) if rest == "items" => list(&self.live, false),
            ("GET", None) if rest == "recoverableItems" => list(&self.recoverable, true),
            ("POST", None) if rest == "items" => {
                if self.live.len() + self.recoverable.len() >= self.limit {
                    return Reply::status(400).json(
                        r#"{"errorCode":"WorkspaceItemsLimitExceeded","message":"The workspace has reached its item limit"}"#,
                    );
                }
                self.created += 1;
                let body = request.body_json();
                let item = (
                    format!("item-{}", self.created),
                    body["type"].as_str().unwrap_or_default().to_owned(),
                    body["displayName"].as_str().unwrap_or_default().to_owned(),
                );
                let reply =
                    serde_json::json!({ "id": item.0, "type": item.1, "displayName": item.2 });
                self.live.push(item);
                Reply::status(201).json(&reply.to_string())
            }
            ("DELETE", Some(("items", id))) => {
                let hard = query.split('&').any(|p| p == "hardDelete=true");
                if hard && self.not_admin {
                    return refused();
                }
                let Some(at) = self.live.iter().position(|i| i.0 == id) else {
                    return Reply::status(404).json(r#"{"errorCode":"ItemNotFound"}"#);
                };
                let item = self.live.remove(at);
                let recovery = matches!(
                    item.1.as_str(),
                    "Notebook" | "AppBackend" | "UserDataFunction"
                );
                if recovery && !hard {
                    self.recoverable.push(item);
                }
                Reply::status(200)
            }
            ("DELETE", Some(("recoverableItems", id))) => {
                if self.cannot_write {
                    return refused();
                }
                let before = self.recoverable.len();
                self.recoverable.retain(|i| i.0 != id);
                if self.recoverable.len() == before {
                    return Reply::status(404).json(r#"{"errorCode":"ItemNotFound"}"#);
                }
                Reply::status(200)
            }
            _ => Reply::status(599),
        }
    }
}

fn serve(
    stream: TcpStream,
    reply_to: &mut dyn FnMut(&Recorded) -> Reply,
    base: &str,
    recorded: &Mutex<Vec<Recorded>>,
    abandoned: &AtomicUsize,
) -> Option<()> {
    let mut reader = BufReader::new(stream.try_clone().ok()?);
    let mut line = String::new();
    reader.read_line(&mut line).ok()?;
    let mut parts = line.split_whitespace();
    let method = parts.next()?.to_owned();
    let target = parts.next()?.to_owned();
    let mut headers = Vec::new();
    loop {
        let mut header = String::new();
        reader.read_line(&mut header).ok()?;
        let header = header.trim_end();
        if header.is_empty() {
            break;
        }
        if let Some((name, value)) = header.split_once(':') {
            headers.push((name.trim().to_owned(), value.trim().to_owned()));
        }
    }
    let find = |name: &str| {
        headers
            .iter()
            .find(|(n, _): &&(String, String)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.clone())
    };
    let mut body = Vec::new();
    if let Some(length) = find("content-length").and_then(|v| v.parse::<usize>().ok()) {
        body.resize(length, 0);
        reader.read_exact(&mut body).ok()?;
    } else if find("transfer-encoding").is_some_and(|v| v.eq_ignore_ascii_case("chunked")) {
        loop {
            let mut size = String::new();
            reader.read_line(&mut size).ok()?;
            let size = usize::from_str_radix(size.trim(), 16).ok()?;
            let mut chunk = vec![0; size + 2];
            reader.read_exact(&mut chunk).ok()?;
            if size == 0 {
                break;
            }
            body.extend_from_slice(&chunk[..size]);
        }
    }

    let request = Recorded {
        method,
        target,
        headers,
        body,
    };
    let reply = &reply_to(&request);
    // Recorded before replying, so the client never sees a reply for an unrecorded request.
    if let Ok(mut all) = recorded.lock() {
        all.push(request);
    }
    let write_result = |stage, result: std::io::Result<()>| {
        result
            .inspect_err(|error| {
                eprintln!(
                    "fake reply HTTP {}, {} body bytes, {stage}: {:?} (OS {:?})",
                    reply.status,
                    reply.body.len(),
                    error.kind(),
                    error.raw_os_error()
                );
            })
            .ok()
    };
    if reply.hang {
        if reply.status != 0 {
            let mut out = &stream;
            write!(
                out,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                reply.body.len() + 1
            )
            .ok()?;
            out.write_all(&reply.body).ok()?;
            out.flush().ok()?;
        }
        // Reads until the client closes the connection (end of stream or an error).
        let mut rest = [0_u8; 256];
        while matches!(reader.read(&mut rest), Ok(n) if n > 0) {}
        abandoned.fetch_add(1, Ordering::SeqCst);
        return Some(());
    }
    if reply.status == 0 {
        return Some(());
    }
    let body = match std::str::from_utf8(&reply.body) {
        Ok(text) => text.replace("{base}", base).into_bytes(),
        Err(_) => reply.body.clone(),
    };
    let mut out = stream;
    let mut head = format!("HTTP/1.1 {} Scripted\r\n", reply.status);
    for (name, value) in &reply.headers {
        head.push_str(&format!("{name}: {}\r\n", value.replace("{base}", base)));
    }
    head.push_str(&format!(
        "Content-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    ));
    write_result("headers", out.write_all(head.as_bytes()))?;
    write_result("body", out.write_all(&body))?;
    write_result("flush", out.flush())
}
