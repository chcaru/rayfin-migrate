//! A static file server on 127.0.0.1 for a built app: the render gates open the app's fixture
//! build through it. In live mode it also answers `POST` requests on one path with a handler (the
//! validation endpoint, see [`super::live`]).

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

/// Answers a `POST` on [`Api::path`]: given the request's `Origin` header (if any), the server's
/// own origin and the body, returns the status, content type and body of the response.
pub(crate) struct Api {
    /// The request path, for example `/__rfm/query`.
    pub(crate) path: &'static str,
    /// The handler.
    pub(crate) handle: Handler,
}

/// An [`Api`] handler: request `Origin`, own origin, body → status, content type, body.
pub(crate) type Handler =
    Arc<dyn Fn(Option<&str>, &str, &[u8]) -> (u16, &'static str, Vec<u8>) + Send + Sync>;

/// What a server serves besides the files under its root.
#[derive(Default)]
pub(crate) struct Extras {
    /// Answers POST on its path.
    pub(crate) api: Option<Api>,
    /// Files served from memory by path (for example /rayfin.config.json): content type, body.
    pub(crate) files: BTreeMap<String, (&'static str, Vec<u8>)>,
    /// Whether files under /assets/ (content-hashed by the bundler) may be cached for good,
    /// as a static host serves them; everything else is `no-store`.
    pub(crate) immutable_assets: bool,
}

/// The largest request body the server reads.
const MAX_BODY: usize = 1 << 20;

/// Serves the files under a directory until dropped. Every response closes its connection.
#[derive(Debug)]
pub(crate) struct StaticServer {
    address: SocketAddr,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl StaticServer {
    /// Starts serving `root` on a free port.
    #[cfg(test)]
    pub(crate) fn start(root: &Path) -> std::io::Result<Self> {
        Self::start_with(root, None)
    }

    /// Starts serving `root` on a free port, with `api` answering its path.
    pub(crate) fn start_with(root: &Path, api: Option<Api>) -> std::io::Result<Self> {
        Self::start_site(
            root,
            Extras {
                api,
                ..Extras::default()
            },
        )
    }

    /// Starts serving `root` and `extras` on a free port.
    pub(crate) fn start_site(root: &Path, extras: Extras) -> std::io::Result<Self> {
        let extras = Arc::new(extras);
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        let address = listener.local_addr()?;
        let stop = Arc::new(AtomicBool::new(false));
        let root = root.to_path_buf();
        let thread = std::thread::Builder::new()
            .name("rfm-gates-static".into())
            .spawn({
                let stop = Arc::clone(&stop);
                move || {
                    for stream in listener.incoming() {
                        if stop.load(Ordering::Relaxed) {
                            break;
                        }
                        let Ok(stream) = stream else { continue };
                        let root = root.clone();
                        let extras = Arc::clone(&extras);
                        let origin = format!("http://{address}");
                        let _ = std::thread::Builder::new()
                            .name("rfm-gates-static-conn".into())
                            .spawn(move || {
                                let _ = respond(stream, &root, &extras, &origin);
                            });
                    }
                }
            })?;
        Ok(Self {
            address,
            stop,
            thread: Some(thread),
        })
    }

    /// `http://127.0.0.1:<port>`.
    pub(crate) fn origin(&self) -> String {
        format!("http://{}", self.address)
    }
}

impl Drop for StaticServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        // Wake the accept loop so that it sees the flag.
        let _ = TcpStream::connect_timeout(&self.address, Duration::from_secs(1));
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn respond(stream: TcpStream, root: &Path, extras: &Extras, origin: &str) -> std::io::Result<()> {
    let api = extras.api.as_ref();
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut request = String::new();
    reader.read_line(&mut request)?;
    let mut length: Option<usize> = None;
    let mut request_origin: Option<String> = None;
    loop {
        let mut header = String::new();
        if reader.read_line(&mut header)? == 0 || header.trim().is_empty() {
            break;
        }
        if let Some((name, value)) = header.split_once(':') {
            let value = value.trim();
            if name.eq_ignore_ascii_case("content-length") {
                length = value.parse().ok();
            } else if name.eq_ignore_ascii_case("origin") {
                request_origin = Some(value.to_owned());
            }
        }
    }
    let mut parts = request.split_whitespace();
    let (method, target) = (
        parts.next().unwrap_or_default(),
        parts.next().unwrap_or("/"),
    );
    if let Some(api) = api.filter(|a| method == "POST" && target == a.path) {
        let (status, content_type, body) = match length {
            Some(n) if n <= MAX_BODY => {
                let mut body = vec![0; n];
                reader.read_exact(&mut body)?;
                (api.handle)(request_origin.as_deref(), origin, &body)
            }
            Some(_) => (
                413,
                "text/plain; charset=utf-8",
                b"request too large".to_vec(),
            ),
            None => (
                411,
                "text/plain; charset=utf-8",
                b"length required".to_vec(),
            ),
        };
        let mut stream = stream;
        write!(
            stream,
            "HTTP/1.1 {status} {}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
            reason(status),
            body.len()
        )?;
        stream.write_all(&body)?;
        return stream.flush();
    }
    let path = target.split(['?', '#']).next().unwrap_or_default();
    let found = if method != "GET" {
        None
    } else if let Some((kind, body)) = extras.files.get(path) {
        Some((*kind, body.clone()))
    } else {
        resolve(root, target).and_then(|file| {
            std::fs::read(&file)
                .ok()
                .map(|body| (content_type(&file), body))
        })
    };
    let cache = if extras.immutable_assets && path.starts_with("/assets/") {
        "public, max-age=31536000, immutable"
    } else {
        "no-store"
    };
    let mut stream = stream;
    match found {
        Some((kind, body)) => {
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nCache-Control: {cache}\r\nConnection: close\r\n\r\n",
                body.len()
            )?;
            stream.write_all(&body)?;
        }
        None => {
            stream.write_all(
                b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            )?;
        }
    }
    stream.flush()
}

const fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        400 => "Bad Request",
        403 => "Forbidden",
        411 => "Length Required",
        413 => "Payload Too Large",
        502 => "Bad Gateway",
        _ => "Error",
    }
}

/// The file a request target names: the path without query or fragment, percent-decoded,
/// relative to the root, with no way out of it.
fn resolve(root: &Path, target: &str) -> Option<PathBuf> {
    let path = target.split(['?', '#']).next().unwrap_or_default();
    let decoded = percent_decode(path)?;
    let mut out = root.to_path_buf();
    for component in Path::new(decoded.trim_start_matches('/')).components() {
        match component {
            Component::Normal(part) => out.push(part),
            Component::CurDir => {}
            _ => return None,
        }
    }
    out.is_file().then_some(out)
}

fn percent_decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = std::str::from_utf8(bytes.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn content_type(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("html") => "text/html; charset=utf-8",
        Some("js" | "mjs") => "text/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("json" | "map") => "application/json",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("ico") => "image/x-icon",
        Some("woff2") => "font/woff2",
        Some("woff") => "font/woff",
        Some("ttf") => "font/ttf",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use std::io::Read;

    use super::*;

    fn get(origin: &str, path: &str) -> String {
        let address = origin.trim_start_matches("http://");
        let mut stream = TcpStream::connect(address).unwrap();
        write!(stream, "GET {path} HTTP/1.1\r\nHost: {address}\r\n\r\n").unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).unwrap();
        response
    }

    #[test]
    fn serves_files_with_their_type_and_nothing_outside_the_root() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("site/assets")).unwrap();
        std::fs::write(dir.path().join("site/assets/a b.js"), "x").unwrap();
        std::fs::write(dir.path().join("secret.txt"), "no").unwrap();
        let server = StaticServer::start(&dir.path().join("site")).unwrap();
        let ok = get(&server.origin(), "/assets/a%20b.js?v=1");
        assert!(ok.starts_with("HTTP/1.1 200"), "{ok}");
        assert!(ok.contains("text/javascript") && ok.ends_with("\r\n\r\nx"));
        assert!(get(&server.origin(), "/../secret.txt").starts_with("HTTP/1.1 404"));
        assert!(get(&server.origin(), "/missing.js").starts_with("HTTP/1.1 404"));
    }

    #[test]
    fn serves_files_from_memory_and_caches_only_hashed_assets() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("assets")).unwrap();
        std::fs::write(dir.path().join("assets/index-1a2b.js"), "x").unwrap();
        std::fs::write(dir.path().join("index.html"), "<p>").unwrap();
        let extras = Extras {
            files: BTreeMap::from([(
                "/config.json".to_owned(),
                ("application/json", b"{}".to_vec()),
            )]),
            immutable_assets: true,
            ..Extras::default()
        };
        let server = StaticServer::start_site(dir.path(), extras).unwrap();
        let config = get(&server.origin(), "/config.json?x=1");
        assert!(config.contains("application/json") && config.ends_with("\r\n\r\n{}"));
        assert!(get(&server.origin(), "/assets/index-1a2b.js").contains("immutable"));
        assert!(get(&server.origin(), "/index.html").contains("no-store"));
    }
}
