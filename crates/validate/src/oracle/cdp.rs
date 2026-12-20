//! A minimal, blocking Chrome DevTools Protocol client.
//!
//! One I/O thread owns the WebSocket. Callers send commands through a channel and wait for the
//! response routed back by id, with a timeout; events are routed to subscribers by method and
//! session. The client is `Send + Sync`, so several threads (one per tab) can share it.

use std::collections::HashMap;
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::Duration;

use serde_json::{Value, json};
use tungstenite::protocol::WebSocketConfig;
use tungstenite::{Message, WebSocket};

/// Largest message accepted from the browser. Summary data of a large worksheet arrives as one
/// message.
const MAX_MESSAGE_BYTES: usize = 512 << 20;

/// How long the I/O thread sleeps when it has nothing to read before checking again.
const POLL: Duration = Duration::from_millis(5);

/// A DevTools protocol failure.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum CdpError {
    /// The connection could not be opened.
    #[error("cannot connect to the DevTools endpoint `{url}`: {message}")]
    Connect {
        /// The endpoint.
        url: String,
        /// What went wrong.
        message: String,
    },
    /// The connection is closed.
    #[error("the DevTools connection is closed: {0}")]
    Closed(String),
    /// No response arrived in time.
    #[error("`{method}` got no response within {} ms", .after.as_millis())]
    Timeout {
        /// The command.
        method: String,
        /// The timeout.
        after: Duration,
    },
    /// The browser answered with an error.
    #[error("`{method}` failed: {message} ({code})")]
    Protocol {
        /// The command.
        method: String,
        /// The protocol error code.
        code: i64,
        /// The protocol error message.
        message: String,
    },
}

type Reply = Result<Value, (i64, String)>;

#[derive(Debug)]
struct Subscriber {
    id: u64,
    method: String,
    session: Option<String>,
    sender: Sender<Value>,
}

#[derive(Debug, Default)]
struct Shared {
    pending: Mutex<HashMap<u64, Sender<Reply>>>,
    subscribers: Mutex<Vec<Subscriber>>,
    closed: Mutex<Option<String>>,
    stop: AtomicBool,
    next_id: AtomicU64,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    // A panic while holding one of these locks cannot leave the maps inconsistent.
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Shared {
    fn next_id(&self) -> u64 {
        self.next_id.fetch_add(1, Ordering::Relaxed) + 1
    }

    fn close(&self, reason: &str) {
        let mut closed = lock(&self.closed);
        if closed.is_none() {
            *closed = Some(reason.to_owned());
        }
        drop(closed);
        // Dropping the senders wakes every waiting caller with a disconnect.
        lock(&self.pending).clear();
        lock(&self.subscribers).clear();
    }

    fn closed_reason(&self) -> Option<String> {
        lock(&self.closed).clone()
    }

    fn route(&self, text: &str) {
        let Ok(message) = serde_json::from_str::<Value>(text) else {
            return;
        };
        if let Some(id) = message.get("id").and_then(Value::as_u64) {
            let Some(sender) = lock(&self.pending).remove(&id) else {
                return;
            };
            let reply = match message.get("error") {
                Some(error) => Err((
                    error
                        .get("code")
                        .and_then(Value::as_i64)
                        .unwrap_or_default(),
                    error
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("unknown error")
                        .to_owned(),
                )),
                None => Ok(message.get("result").cloned().unwrap_or(Value::Null)),
            };
            let _ = sender.send(reply);
        } else if let Some(method) = message.get("method").and_then(Value::as_str) {
            let session = message.get("sessionId").and_then(Value::as_str);
            let params = message.get("params").cloned().unwrap_or(Value::Null);
            lock(&self.subscribers).retain(|subscriber| {
                if subscriber.method != method || subscriber.session.as_deref() != session {
                    return true;
                }
                subscriber.sender.send(params.clone()).is_ok()
            });
        }
    }
}

/// A DevTools protocol connection.
#[derive(Debug)]
pub struct Cdp {
    shared: Arc<Shared>,
    outgoing: Sender<String>,
    io: Mutex<Option<JoinHandle<()>>>,
}

impl Cdp {
    /// Connects to a DevTools WebSocket endpoint (`ws://host:port/path`).
    ///
    /// # Errors
    ///
    /// Returns [`CdpError::Connect`] when the endpoint cannot be reached or refuses the
    /// handshake.
    pub fn connect(url: &str, timeout: Duration) -> Result<Self, CdpError> {
        let error = |message: String| CdpError::Connect {
            url: url.to_owned(),
            message,
        };
        let authority = url
            .strip_prefix("ws://")
            .and_then(|rest| rest.split('/').next())
            .ok_or_else(|| error("not a ws:// URL".into()))?;
        let address = authority
            .to_socket_addrs()
            .map_err(|e| error(e.to_string()))?
            .next()
            .ok_or_else(|| error("the host does not resolve".into()))?;
        let stream =
            TcpStream::connect_timeout(&address, timeout).map_err(|e| error(e.to_string()))?;
        stream
            .set_read_timeout(Some(timeout))
            .map_err(|e| error(e.to_string()))?;
        let _ = stream.set_nodelay(true);
        let config = WebSocketConfig::default()
            .max_message_size(Some(MAX_MESSAGE_BYTES))
            .max_frame_size(Some(MAX_MESSAGE_BYTES));
        let (socket, _) = tungstenite::client::client_with_config(url, stream, Some(config))
            .map_err(|e| error(e.to_string()))?;
        // Non-blocking, not a short read timeout: on Windows a receive that times out leaves the
        // connection in an indeterminate state (Winsock's `SO_RCVTIMEO`), which surfaced once as a
        // desynchronised frame ("reserved bits are non-zero") after thousands of 5 ms timeouts.
        socket
            .get_ref()
            .set_nonblocking(true)
            .map_err(|e| error(e.to_string()))?;
        let shared = Arc::new(Shared::default());
        let (outgoing, queue) = mpsc::channel();
        let io = std::thread::Builder::new()
            .name("rfm-oracle-cdp".into())
            .spawn({
                let shared = Arc::clone(&shared);
                move || io_loop(socket, &queue, &shared)
            })
            .map_err(|e| error(e.to_string()))?;
        Ok(Self {
            shared,
            outgoing,
            io: Mutex::new(Some(io)),
        })
    }

    /// Sends a command and waits for its result. `session` routes the command to an attached
    /// target (flattened session); `None` addresses the browser.
    ///
    /// # Errors
    ///
    /// Returns [`CdpError::Timeout`] when no response arrives in time, [`CdpError::Protocol`]
    /// when the browser answers with an error and [`CdpError::Closed`] when the connection is
    /// gone.
    pub fn call(
        &self,
        session: Option<&str>,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, CdpError> {
        let id = self.shared.next_id();
        let mut message = json!({ "id": id, "method": method, "params": params });
        if let Some(session) = session {
            message["sessionId"] = Value::from(session);
        }
        let (sender, receiver) = mpsc::channel();
        lock(&self.shared.pending).insert(id, sender);
        if let Some(reason) = self.shared.closed_reason() {
            lock(&self.shared.pending).remove(&id);
            return Err(CdpError::Closed(reason));
        }
        if self.outgoing.send(message.to_string()).is_err() {
            lock(&self.shared.pending).remove(&id);
            return Err(CdpError::Closed("the I/O thread stopped".into()));
        }
        match receiver.recv_timeout(timeout) {
            Ok(Ok(result)) => Ok(result),
            Ok(Err((code, message))) => Err(CdpError::Protocol {
                method: method.to_owned(),
                code,
                message,
            }),
            Err(RecvTimeoutError::Timeout) => {
                lock(&self.shared.pending).remove(&id);
                Err(CdpError::Timeout {
                    method: method.to_owned(),
                    after: timeout,
                })
            }
            Err(RecvTimeoutError::Disconnected) => Err(CdpError::Closed(
                self.shared
                    .closed_reason()
                    .unwrap_or_else(|| "the connection closed".into()),
            )),
        }
    }

    /// Subscribes to an event. Events are queued from now until the subscription is dropped.
    #[must_use]
    pub fn subscribe(&self, session: Option<&str>, method: &str) -> Subscription {
        let (sender, receiver) = mpsc::channel();
        let id = self.shared.next_id();
        if self.shared.closed_reason().is_none() {
            lock(&self.shared.subscribers).push(Subscriber {
                id,
                method: method.to_owned(),
                session: session.map(str::to_owned),
                sender,
            });
        }
        Subscription {
            id,
            receiver,
            shared: Arc::clone(&self.shared),
        }
    }

    /// Closes the connection and stops the I/O thread. Pending calls fail with
    /// [`CdpError::Closed`]. Idempotent.
    pub fn shutdown(&self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        if let Some(io) = lock(&self.io).take() {
            let _ = io.join();
        }
        self.shared.close("the client shut down");
    }
}

impl Drop for Cdp {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Events of one method, queued until the subscription is dropped.
#[derive(Debug)]
pub struct Subscription {
    id: u64,
    receiver: Receiver<Value>,
    shared: Arc<Shared>,
}

impl Subscription {
    /// Waits for the next event's parameters. `None` on timeout or when the connection closed.
    #[must_use]
    pub fn next(&self, timeout: Duration) -> Option<Value> {
        self.receiver.recv_timeout(timeout).ok()
    }
}

impl Drop for Subscription {
    fn drop(&mut self) {
        lock(&self.shared.subscribers).retain(|subscriber| subscriber.id != self.id);
    }
}

fn io_loop(mut socket: WebSocket<TcpStream>, queue: &Receiver<String>, shared: &Shared) {
    let reason = loop {
        if shared.stop.load(Ordering::Relaxed) {
            let _ = socket.close(None);
            let _ = socket.flush();
            break "the client shut down".to_owned();
        }
        let mut failed = None;
        while let Ok(text) = queue.try_recv() {
            match socket.send(Message::text(text)) {
                // Not sent yet: the frame stays in tungstenite's write buffer for the next flush.
                Err(tungstenite::Error::Io(error)) if would_block(&error) => {}
                Err(error) => {
                    failed = Some(format!("send failed: {error}"));
                    break;
                }
                Ok(()) => {}
            }
        }
        if let Some(reason) = failed {
            break reason;
        }
        match socket.read() {
            Ok(Message::Text(text)) => shared.route(text.as_str()),
            Ok(Message::Binary(bytes)) => {
                if let Ok(text) = std::str::from_utf8(&bytes) {
                    shared.route(text);
                }
            }
            Ok(Message::Close(_)) => break "the browser closed the connection".to_owned(),
            Ok(_) => {}
            Err(tungstenite::Error::Io(error)) if would_block(&error) => {
                // Nothing to read: a partial frame stays buffered in tungstenite; flush pending
                // writes (a pong, for instance) and poll again.
                match socket.flush() {
                    Err(tungstenite::Error::Io(error)) if !would_block(&error) => {
                        break format!("send failed: {error}");
                    }
                    _ => {}
                }
                std::thread::sleep(POLL);
            }
            Err(error) => break format!("read failed: {error}"),
        }
    };
    shared.close(&reason);
}

/// Whether an I/O error only says the non-blocking socket has nothing to do now.
fn would_block(error: &std::io::Error) -> bool {
    error.kind() == std::io::ErrorKind::WouldBlock
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::time::Instant;

    /// An in-process DevTools endpoint driven by a script.
    fn fake_server(script: impl FnOnce(WebSocket<TcpStream>) + Send + 'static) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            script(tungstenite::accept(stream).unwrap());
        });
        format!("ws://127.0.0.1:{port}/devtools/browser/fake")
    }

    fn read_json(socket: &mut WebSocket<TcpStream>) -> Value {
        loop {
            if let Message::Text(text) = socket.read().unwrap() {
                return serde_json::from_str(text.as_str()).unwrap();
            }
        }
    }

    fn send_json(socket: &mut WebSocket<TcpStream>, value: &Value) {
        socket.send(Message::text(value.to_string())).unwrap();
    }

    /// Timeout of steps that must succeed. Generous, so that a busy machine does not fail the
    /// test; it is reached only when something is broken.
    const PATIENT: Duration = Duration::from_secs(30);

    #[test]
    fn responses_are_routed_by_id_even_out_of_order() {
        // The two calls are sent from two threads in no particular order: the server tells
        // them apart by method and answers both only once both are pending, the later first.
        let url = fake_server(|mut socket| {
            let a = read_json(&mut socket);
            let b = read_json(&mut socket);
            let (first, second) = if a["method"] == "A.one" {
                (a, b)
            } else {
                (b, a)
            };
            assert_eq!(first["method"], "A.one");
            assert_eq!(second["method"], "A.two");
            assert_eq!(second["sessionId"], "S1");
            send_json(
                &mut socket,
                &json!({ "id": second["id"], "result": { "n": 2 } }),
            );
            send_json(
                &mut socket,
                &json!({ "id": first["id"], "result": { "n": 1 } }),
            );
            let _ = socket.read();
        });
        let cdp = Arc::new(Cdp::connect(&url, PATIENT).unwrap());
        let first = std::thread::spawn({
            let cdp = Arc::clone(&cdp);
            move || cdp.call(None, "A.one", json!({}), PATIENT)
        });
        let second = cdp.call(Some("S1"), "A.two", json!({}), PATIENT).unwrap();
        assert_eq!(second, json!({ "n": 2 }));
        assert_eq!(first.join().unwrap().unwrap(), json!({ "n": 1 }));
    }

    #[test]
    fn protocol_errors_and_timeouts_are_typed() {
        let url = fake_server(|mut socket| {
            let call = read_json(&mut socket);
            send_json(
                &mut socket,
                &json!({ "id": call["id"], "error": { "code": -32000, "message": "nope" } }),
            );
            let _ignored = read_json(&mut socket);
            let late = read_json(&mut socket);
            std::thread::sleep(Duration::from_millis(50));
            send_json(&mut socket, &json!({ "id": late["id"], "result": {} }));
            let _ = socket.read();
        });
        let cdp = Cdp::connect(&url, PATIENT).unwrap();
        let error = cdp.call(None, "X.fail", json!({}), PATIENT).unwrap_err();
        assert_eq!(
            error,
            CdpError::Protocol {
                method: "X.fail".into(),
                code: -32000,
                message: "nope".into()
            }
        );
        let started = Instant::now();
        let error = cdp
            .call(None, "X.never", json!({}), Duration::from_millis(200))
            .unwrap_err();
        assert!(matches!(error, CdpError::Timeout { ref method, .. } if method == "X.never"));
        assert!(
            started.elapsed() < PATIENT,
            "the call returns at its own timeout"
        );
        // A late answer to a timed-out call is dropped and does not disturb the next call.
        assert_eq!(
            cdp.call(None, "X.late", json!({}), PATIENT).unwrap(),
            json!({})
        );
    }

    #[test]
    fn events_reach_matching_subscribers_only() {
        let url = fake_server(|mut socket| {
            let call = read_json(&mut socket);
            for (method, session) in [("E.a", "S2"), ("E.b", "S1"), ("E.a", "S1")] {
                send_json(
                    &mut socket,
                    &json!({ "method": method, "sessionId": session, "params": { "from": session } }),
                );
            }
            send_json(&mut socket, &json!({ "id": call["id"], "result": {} }));
            let _ = socket.read();
        });
        let cdp = Cdp::connect(&url, PATIENT).unwrap();
        let events = cdp.subscribe(Some("S1"), "E.a");
        cdp.call(None, "Go", json!({}), PATIENT).unwrap();
        assert_eq!(events.next(PATIENT), Some(json!({ "from": "S1" })));
        assert_eq!(events.next(Duration::from_millis(100)), None);
        drop(events);
        assert!(lock(&cdp.shared.subscribers).is_empty());
    }

    #[test]
    fn a_closed_connection_fails_pending_and_later_calls() {
        let url = fake_server(|mut socket| {
            let _call = read_json(&mut socket);
            socket.close(None).unwrap();
            let _ = socket.flush();
            let _ = socket.read();
        });
        let cdp = Cdp::connect(&url, PATIENT).unwrap();
        let error = cdp.call(None, "Hang", json!({}), PATIENT).unwrap_err();
        assert!(matches!(error, CdpError::Closed(_)), "{error:?}");
        let error = cdp.call(None, "After", json!({}), PATIENT).unwrap_err();
        assert!(matches!(error, CdpError::Closed(_)), "{error:?}");
    }

    #[test]
    fn large_messages_arrive_whole() {
        let url = fake_server(|mut socket| {
            let call = read_json(&mut socket);
            let big = "x".repeat(8 << 20);
            send_json(
                &mut socket,
                &json!({ "id": call["id"], "result": { "big": big } }),
            );
            let _ = socket.read();
        });
        let cdp = Cdp::connect(&url, PATIENT).unwrap();
        let result = cdp.call(None, "Big", json!({}), PATIENT).unwrap();
        assert_eq!(result["big"].as_str().unwrap().len(), 8 << 20);
    }

    #[test]
    fn connect_errors_are_typed() {
        // An endpoint that accepts the connection and closes it without a handshake. Probing a
        // port that was just freed would race with other processes taking it.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || drop(listener.accept()));
        let error = Cdp::connect(&format!("ws://127.0.0.1:{port}/x"), PATIENT).unwrap_err();
        assert!(matches!(error, CdpError::Connect { .. }), "{error:?}");
        server.join().unwrap();
        assert!(matches!(
            Cdp::connect("http://127.0.0.1:1/x", PATIENT),
            Err(CdpError::Connect { .. })
        ));
    }
}
