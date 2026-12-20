//! The host page: a tiny HTTP server on 127.0.0.1 that serves one page embedding the view.
//!
//! Tableau's Embedding API must run in a page served over HTTP, so the harness serves its own:
//! the API script from the view's origin, a `<tableau-viz>` element and the harness's page
//! script ([`ORACLE_JS`]), which the Rust side drives through `Runtime.evaluate`.

use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

use rfm_ir::oracle::Size;

use super::OracleError;

/// The page template. Placeholders: `{{API_URL}}`, `{{VIEW_URL}}`, `{{WIDTH}}`, `{{HEIGHT}}`,
/// `{{ORACLE_JS}}`.
const HOST_HTML: &str = include_str!("assets/host.html");

/// The page script that talks to Tableau; see its header.
pub const ORACLE_JS: &str = include_str!("assets/oracle.js");

/// Path of the Embedding API v3 script on a Tableau server.
const API_PATH: &str = "/javascripts/api/tableau.embedding.3.latest.min.js";

/// The scheme, host and port of an `http(s)` URL, for example `https://public.tableau.com`.
///
/// # Errors
///
/// Returns [`OracleError::InvalidRequest`] when the URL is not an absolute `http` or `https`
/// URL with a host.
pub fn origin(url: &str) -> Result<String, OracleError> {
    let invalid =
        |why: &str| OracleError::InvalidRequest(format!("invalid view URL `{url}`: {why}"));
    let (scheme, rest) = url
        .split_once("://")
        .ok_or_else(|| invalid("not an absolute URL"))?;
    let scheme = scheme.to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        return Err(invalid("only http and https are supported"));
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let host = authority.rsplit('@').next().unwrap_or_default();
    if host.is_empty()
        || authority.contains('@')
        || !host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':' | '[' | ']'))
    {
        return Err(invalid("missing or unsupported host"));
    }
    if url.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(invalid("contains whitespace"));
    }
    Ok(format!("{scheme}://{}", host.to_ascii_lowercase()))
}

/// The URL of the Embedding API script served by the view's own server.
///
/// # Errors
///
/// As [`origin`].
pub fn embedding_api_url(view_url: &str) -> Result<String, OracleError> {
    Ok(format!("{}{API_PATH}", origin(view_url)?))
}

/// Builds the host page for a view: the page loads [`load_url`]`(view_url, refresh)`.
///
/// # Errors
///
/// As [`origin`].
pub fn host_page(view_url: &str, viewport: Size, refresh: bool) -> Result<String, OracleError> {
    let api = embedding_api_url(view_url)?;
    Ok(HOST_HTML
        .replace("{{API_URL}}", &escape_attribute(&api))
        .replace(
            "{{VIEW_URL}}",
            &escape_attribute(&load_url(view_url, refresh)),
        )
        .replace("{{WIDTH}}", &viewport.width.to_string())
        .replace("{{HEIGHT}}", &viewport.height.to_string())
        .replace("{{ORACLE_JS}}", ORACLE_JS))
}

/// The URL parameter that asks Tableau Server, Tableau Cloud or Tableau Public to compute a view
/// afresh rather than answer from its cache of the view.
const REFRESH_PARAMETER: &str = ":refresh";

/// The address the page loads for a view: `view_url` with `:refresh=yes` added when `refresh`
/// holds and the URL does not set `:refresh` itself (an explicit value is kept either way).
#[must_use]
pub fn load_url(view_url: &str, refresh: bool) -> String {
    if !refresh || refresh_value(view_url).is_some() {
        return view_url.to_owned();
    }
    let (address, fragment) = match view_url.find('#') {
        Some(at) => view_url.split_at(at),
        None => (view_url, ""),
    };
    let separator = match address.find('?') {
        None => "?",
        Some(at) if at + 1 == address.len() || address.ends_with('&') => "",
        Some(_) => "&",
    };
    format!("{address}{separator}{REFRESH_PARAMETER}=yes{fragment}")
}

/// Whether the page for `view_url` asks the server for a fresh computation, as a capture
/// records in its provenance's `refreshed`.
#[must_use]
pub fn loads_fresh(view_url: &str, refresh: bool) -> bool {
    asks_refresh(&load_url(view_url, refresh))
}

/// Whether loading `url` asks the server for a fresh computation: its `:refresh` parameter is
/// `yes`, `y` or `true`.
#[must_use]
fn asks_refresh(url: &str) -> bool {
    refresh_value(url).is_some_and(|value| {
        ["yes", "y", "true"]
            .iter()
            .any(|yes| value.eq_ignore_ascii_case(yes))
    })
}

/// The value of the URL's `:refresh` parameter, when it has one.
fn refresh_value(url: &str) -> Option<&str> {
    let address = url.split('#').next().unwrap_or_default();
    let (_, query) = address.split_once('?')?;
    query.split('&').find_map(|pair| {
        let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
        name.eq_ignore_ascii_case(REFRESH_PARAMETER)
            .then_some(value)
    })
}

fn escape_attribute(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

/// Serves one page on `http://127.0.0.1:<port>/` until dropped.
#[derive(Debug)]
pub struct HostServer {
    address: SocketAddr,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl HostServer {
    /// Starts serving `page` on an ephemeral port.
    ///
    /// # Errors
    ///
    /// Returns [`OracleError::HostServer`] when the socket cannot be opened.
    pub fn start(page: String) -> Result<Self, OracleError> {
        let listener = TcpListener::bind("127.0.0.1:0").map_err(OracleError::HostServer)?;
        listener
            .set_nonblocking(true)
            .map_err(OracleError::HostServer)?;
        let address = listener.local_addr().map_err(OracleError::HostServer)?;
        let stop = Arc::new(AtomicBool::new(false));
        let page = Arc::new(page);
        let thread = std::thread::Builder::new()
            .name("rfm-oracle-host".into())
            .spawn({
                let stop = Arc::clone(&stop);
                move || {
                    while !stop.load(Ordering::Relaxed) {
                        match listener.accept() {
                            Ok((stream, _)) => {
                                let _ = serve(stream, &page);
                            }
                            Err(_) => std::thread::sleep(Duration::from_millis(10)),
                        }
                    }
                }
            })
            .map_err(OracleError::HostServer)?;
        Ok(Self {
            address,
            stop,
            thread: Some(thread),
        })
    }

    /// The page's URL.
    #[must_use]
    pub fn url(&self) -> String {
        format!("http://{}/", self.address)
    }
}

impl Drop for HostServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn serve(stream: TcpStream, page: &str) -> std::io::Result<()> {
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    stream.set_write_timeout(Some(Duration::from_secs(5)))?;
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut request_line = String::new();
    reader.read_line(&mut request_line)?;
    // Drain the headers.
    let mut header = String::new();
    let mut total = 0;
    while reader.read_line(&mut header)? > 2 && total < 64 * 1024 {
        total += header.len();
        header.clear();
    }
    let mut parts = request_line.split_whitespace();
    let (method, path) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
    let (status, body) = match (method, path) {
        ("GET", "/" | "/index.html") => ("200 OK", page),
        _ => ("404 Not Found", "not found"),
    };
    let content_type = if status.starts_with("200") {
        "text/html; charset=utf-8"
    } else {
        "text/plain; charset=utf-8"
    };
    let mut stream = stream;
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        body.len()
    )?;
    stream.write_all(body.as_bytes())?;
    stream.flush()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    const VIEWPORT: Size = Size {
        width: 1600,
        height: 1100,
    };

    #[test]
    fn origin_accepts_http_urls_only() {
        assert_eq!(
            origin("https://Example.TEST/views/Book/Sheet?:embed=y").unwrap(),
            "https://example.test"
        );
        assert_eq!(
            origin("http://localhost:8080/views/a/b").unwrap(),
            "http://localhost:8080"
        );
        for bad in [
            "example.test/views/a",
            "file:///c:/x",
            "javascript://x",
            "https:///views",
            "https://user@host/x",
            "https://host/x y",
            "https://ho\"st/x",
        ] {
            assert!(
                matches!(origin(bad), Err(OracleError::InvalidRequest(_))),
                "{bad}"
            );
        }
    }

    #[test]
    fn page_loads_the_api_from_the_view_origin_and_escapes_the_url() {
        let page = host_page(
            "https://example.test/views/Book/Sheet?a=1&b=\"2\"",
            VIEWPORT,
            false,
        )
        .unwrap();
        assert!(page.contains(
            r#"src="https://example.test/javascripts/api/tableau.embedding.3.latest.min.js""#
        ));
        assert!(
            page.contains(r#"src="https://example.test/views/Book/Sheet?a=1&amp;b=&quot;2&quot;""#)
        );
        assert!(page.contains(r#"width="1600""#) && page.contains(r#"height="1100""#));
        assert!(page.contains("window.rfmOracle"));
        assert!(!page.contains("{{"), "every placeholder is filled");
    }

    #[test]
    fn the_page_asks_for_a_fresh_view_unless_told_not_to() {
        let view = "https://example.test/views/Book/Sheet";
        assert!(
            host_page(view, VIEWPORT, true)
                .unwrap()
                .contains(r#"src="https://example.test/views/Book/Sheet?:refresh=yes""#)
        );
        assert!(
            host_page(view, VIEWPORT, false)
                .unwrap()
                .contains(r#"src="https://example.test/views/Book/Sheet""#)
        );
        for (url, loaded) in [
            (view, "https://example.test/views/Book/Sheet?:refresh=yes"),
            (
                "https://example.test/views/Book/Sheet?:embed=y#tab",
                "https://example.test/views/Book/Sheet?:embed=y&:refresh=yes#tab",
            ),
            (
                "https://example.test/views/B/S?",
                "https://example.test/views/B/S?:refresh=yes",
            ),
            // An explicit value is the caller's: kept as it is.
            (
                "https://example.test/views/B/S?:refresh=no",
                "https://example.test/views/B/S?:refresh=no",
            ),
            (
                "https://example.test/views/B/S?:Refresh=Y",
                "https://example.test/views/B/S?:Refresh=Y",
            ),
        ] {
            assert_eq!(load_url(url, true), loaded, "{url}");
            assert_eq!(load_url(url, false), url, "{url}");
        }
        // What the capture records: the default asks; the switch, or an explicit `no`, does not.
        assert!(loads_fresh(view, true));
        assert!(loads_fresh(
            "https://example.test/views/B/S?:Refresh=Y",
            false
        ));
        assert!(!loads_fresh(view, false));
        assert!(!loads_fresh(
            "https://example.test/views/B/S?:refresh=no",
            true
        ));
        assert!(!asks_refresh(
            "https://example.test/views/B/S#?:refresh=yes"
        ));
    }

    #[test]
    fn page_script_cannot_close_its_script_element() {
        assert!(!ORACLE_JS.to_ascii_lowercase().contains("</script"));
    }

    fn get(url: &str, path: &str) -> String {
        let address = url.trim_start_matches("http://").trim_end_matches('/');
        let mut stream = TcpStream::connect(address).unwrap();
        write!(stream, "GET {path} HTTP/1.1\r\nHost: {address}\r\n\r\n").unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).unwrap();
        response
    }

    #[test]
    fn server_serves_the_page_and_nothing_else() {
        let server = HostServer::start("<p>hello</p>".into()).unwrap();
        let url = server.url();
        assert!(url.starts_with("http://127.0.0.1:"));
        let ok = get(&url, "/");
        assert!(ok.starts_with("HTTP/1.1 200 OK"));
        assert!(ok.ends_with("<p>hello</p>"));
        assert!(ok.contains("Content-Length: 12"));
        assert!(get(&url, "/favicon.ico").starts_with("HTTP/1.1 404"));
        // Dropping joins the server thread, which owns the listener. Probing the freed port
        // would race with other processes taking it.
        drop(server);
    }
}
