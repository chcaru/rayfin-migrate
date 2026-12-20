//! OneLake file access through its ADLS Gen2-compatible endpoint.
//!
//! Paths are `<itemId>/Files/...` inside the workspace, which is the file system. An upload is
//! three steps: create an empty file (`PUT ?resource=file`), append chunks at explicit positions
//! (`PATCH ?action=append&position=N`), and commit them (`PATCH ?action=flush&position=<len>`).

use std::io::Read;

use serde::Deserialize;

use crate::auth::Audience;
use crate::encoding::{encode_component, encode_path};
use crate::error::Error;
use crate::http::{HttpClient, Method, Request};

/// The public OneLake DFS endpoint.
pub const ONELAKE_DFS: &str = "https://onelake.dfs.fabric.microsoft.com";

/// The storage service version sent with every request.
pub const STORAGE_VERSION: &str = "2023-11-03";

/// Default upload chunk: 4 MiB, well under the service's per-append limit.
pub const DEFAULT_CHUNK: usize = 4 * 1024 * 1024;

/// An entry of a directory listing.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct PathEntry {
    /// The path relative to the file system (the workspace), for example
    /// `<itemId>/Files/a.txt`.
    pub name: String,
    /// Whether the entry is a directory. The service sends the string `"true"`.
    #[serde(default, deserialize_with = "bool_from_string")]
    pub is_directory: bool,
    /// The size in bytes. The service sends a string.
    #[serde(default, deserialize_with = "u64_from_string")]
    pub content_length: u64,
    /// The last-modified time, as an HTTP date.
    #[serde(default)]
    pub last_modified: Option<String>,
}

fn bool_from_string<'de, D: serde::Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
    let value = serde_json::Value::deserialize(d)?;
    Ok(match value {
        serde_json::Value::Bool(b) => b,
        serde_json::Value::String(s) => s.eq_ignore_ascii_case("true"),
        _ => false,
    })
}

fn u64_from_string<'de, D: serde::Deserializer<'de>>(d: D) -> Result<u64, D::Error> {
    let value = serde_json::Value::deserialize(d)?;
    Ok(match value {
        serde_json::Value::Number(n) => n.as_u64().unwrap_or(0),
        serde_json::Value::String(s) => s.parse().unwrap_or(0),
        _ => 0,
    })
}

/// A blocking OneLake client for one workspace.
#[derive(Debug, Clone)]
pub struct OneLakeClient {
    http: HttpClient,
    base: String,
    workspace_id: String,
    chunk: usize,
}

impl OneLakeClient {
    /// A client for the public endpoint.
    #[must_use]
    pub fn new(http: HttpClient, workspace_id: &str) -> Self {
        Self::with_base_url(http, ONELAKE_DFS, workspace_id)
    }

    /// A client for another endpoint (tests).
    #[must_use]
    pub fn with_base_url(http: HttpClient, base: &str, workspace_id: &str) -> Self {
        Self {
            http,
            base: base.trim_end_matches('/').to_owned(),
            workspace_id: workspace_id.to_owned(),
            chunk: DEFAULT_CHUNK,
        }
    }

    /// Replaces the upload chunk size (at least 1 byte).
    #[must_use]
    pub fn with_chunk_size(mut self, chunk: usize) -> Self {
        self.chunk = chunk.max(1);
        self
    }

    fn file_url(&self, item_id: &str, path: &str, query: &str) -> String {
        let path = path.trim_start_matches('/');
        let mut url = format!(
            "{}/{}/{}/{}",
            self.base,
            encode_component(&self.workspace_id),
            encode_component(item_id),
            encode_path(path)
        );
        if !query.is_empty() {
            url.push('?');
            url.push_str(query);
        }
        url
    }

    fn request(&self, method: Method, url: String) -> Request {
        Request::new(method, url, Audience::Storage).header("x-ms-version", STORAGE_VERSION)
    }

    /// Creates an empty file, replacing any file at the path. Parent directories are created.
    ///
    /// # Errors
    ///
    /// Any [`Error`].
    pub fn create_file(&self, item_id: &str, path: &str) -> Result<(), Error> {
        let url = self.file_url(item_id, path, "resource=file");
        self.http
            .send(&self.request(Method::Put, url).bytes(Vec::new()))?;
        Ok(())
    }

    /// Appends uncommitted data at `position`. Appending the same bytes at the same position
    /// again is harmless, so appends are retried like idempotent requests.
    ///
    /// # Errors
    ///
    /// Any [`Error`].
    pub fn append(
        &self,
        item_id: &str,
        path: &str,
        position: u64,
        data: Vec<u8>,
    ) -> Result<(), Error> {
        let url = self.file_url(item_id, path, &format!("action=append&position={position}"));
        self.http
            .send(&self.request(Method::Patch, url).bytes(data).idempotent())?;
        Ok(())
    }

    /// Commits appended data up to `length` bytes.
    ///
    /// # Errors
    ///
    /// Any [`Error`].
    pub fn flush(&self, item_id: &str, path: &str, length: u64) -> Result<(), Error> {
        let url = self.file_url(item_id, path, &format!("action=flush&position={length}"));
        self.http.send(
            &self
                .request(Method::Patch, url)
                .bytes(Vec::new())
                .idempotent(),
        )?;
        Ok(())
    }

    /// Uploads everything `reader` yields to a new file at `path`, in chunks, then flushes.
    /// Returns the number of bytes uploaded. Only one chunk is held in memory.
    ///
    /// # Errors
    ///
    /// [`Error::Io`] when reading fails, and any [`Error`] from the service.
    pub fn upload(&self, item_id: &str, path: &str, reader: &mut dyn Read) -> Result<u64, Error> {
        self.create_file(item_id, path)?;
        let mut position = 0_u64;
        loop {
            let chunk = read_chunk(reader, self.chunk)?;
            if chunk.is_empty() {
                break;
            }
            let length = chunk.len() as u64;
            self.append(item_id, path, position, chunk)?;
            position += length;
        }
        self.flush(item_id, path, position)?;
        Ok(position)
    }

    /// Uploads a byte slice.
    ///
    /// # Errors
    ///
    /// Any [`Error`].
    pub fn upload_bytes(&self, item_id: &str, path: &str, bytes: &[u8]) -> Result<u64, Error> {
        let mut reader = bytes;
        self.upload(item_id, path, &mut reader)
    }

    /// Reads a whole file. `None` when it does not exist.
    ///
    /// # Errors
    ///
    /// Any [`Error`] other than not found.
    pub fn read(&self, item_id: &str, path: &str) -> Result<Option<Vec<u8>>, Error> {
        let url = self.file_url(item_id, path, "");
        match self.http.send(&self.request(Method::Get, url)) {
            Ok(response) => Ok(Some(response.body)),
            Err(error) if error.status() == Some(404) => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// Lists a directory (`<itemId>/<directory>`). `None` when it does not exist.
    ///
    /// # Errors
    ///
    /// Any [`Error`] other than not found.
    pub fn list(
        &self,
        item_id: &str,
        directory: &str,
        recursive: bool,
    ) -> Result<Option<Vec<PathEntry>>, Error> {
        #[derive(Deserialize)]
        struct Listing {
            #[serde(default)]
            paths: Vec<PathEntry>,
        }
        let directory = format!("{item_id}/{}", directory.trim_matches('/'));
        let mut entries = Vec::new();
        let mut continuation: Option<String> = None;
        let mut seen = std::collections::BTreeSet::new();
        loop {
            let mut url = format!(
                "{}/{}?resource=filesystem&recursive={recursive}&directory={}",
                self.base,
                encode_component(&self.workspace_id),
                encode_component(&directory)
            );
            if let Some(token) = &continuation {
                url.push_str(&format!("&continuation={}", encode_component(token)));
            }
            let response = match self.http.send(&self.request(Method::Get, url)) {
                Ok(response) => response,
                Err(error) if error.status() == Some(404) => return Ok(None),
                Err(error) => return Err(error),
            };
            let listing: Listing = response.json("GET OneLake ?resource=filesystem")?;
            entries.extend(listing.paths);
            match response.header("x-ms-continuation") {
                Some(token) if !token.is_empty() => {
                    if !seen.insert(token.to_owned()) {
                        return Err(Error::UnexpectedResponse {
                            context: "GET OneLake ?resource=filesystem".to_owned(),
                            message: "the service repeated a continuation token".to_owned(),
                        });
                    }
                    continuation = Some(token.to_owned());
                }
                _ => return Ok(Some(entries)),
            }
        }
    }

    /// Deletes a file, or a directory with `recursive`. Returns false when nothing was there.
    ///
    /// # Errors
    ///
    /// Any [`Error`] other than not found.
    pub fn delete(&self, item_id: &str, path: &str, recursive: bool) -> Result<bool, Error> {
        let query = if recursive { "recursive=true" } else { "" };
        let url = self.file_url(item_id, path, query);
        match self.http.send(&self.request(Method::Delete, url)) {
            Ok(_) => Ok(true),
            Err(error) if error.status() == Some(404) => Ok(false),
            Err(error) => Err(error),
        }
    }
}

/// Reads up to `size` bytes, fewer only at the end of the input.
fn read_chunk(reader: &mut dyn Read, size: usize) -> Result<Vec<u8>, std::io::Error> {
    let mut chunk = Vec::with_capacity(size);
    reader.take(size as u64).read_to_end(&mut chunk)?;
    Ok(chunk)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::testing::{FakeClock, FakeServer, Reply, StaticTokens};

    fn client(server: &FakeServer) -> OneLakeClient {
        let http = HttpClient::new(Arc::new(StaticTokens)).with_clock(Arc::new(FakeClock::new()));
        OneLakeClient::with_base_url(http, server.base(), "ws")
    }

    #[test]
    fn uploads_in_positioned_chunks_then_flushes() {
        let server = FakeServer::start(vec![
            Reply::status(201),
            Reply::status(202),
            Reply::status(503),
            Reply::status(202),
            Reply::status(202),
            Reply::status(200),
        ]);
        let data = b"0123456789";
        let uploaded = client(&server)
            .with_chunk_size(4)
            .upload_bytes("item", "Files/rfm/a b.hyper", data)
            .unwrap();
        assert_eq!(uploaded, 10);
        let requests = server.requests();
        let summary: Vec<_> = requests
            .iter()
            .map(|r| (r.method.as_str(), r.target.as_str(), r.body.as_slice()))
            .collect();
        let path = "/ws/item/Files/rfm/a%20b.hyper";
        assert_eq!(
            summary,
            [
                ("PUT", &*format!("{path}?resource=file"), &b""[..]),
                (
                    "PATCH",
                    &*format!("{path}?action=append&position=0"),
                    b"0123"
                ),
                // The 503 is retried at the same position.
                (
                    "PATCH",
                    &*format!("{path}?action=append&position=4"),
                    b"4567"
                ),
                (
                    "PATCH",
                    &*format!("{path}?action=append&position=4"),
                    b"4567"
                ),
                ("PATCH", &*format!("{path}?action=append&position=8"), b"89"),
                ("PATCH", &*format!("{path}?action=flush&position=10"), b""),
            ]
        );
        assert_eq!(requests[0].header("content-length"), Some("0"));
        assert_eq!(requests[5].header("content-length"), Some("0"));
        assert!(
            requests
                .iter()
                .all(|r| r.header("x-ms-version") == Some(STORAGE_VERSION))
        );
    }

    #[test]
    fn an_empty_upload_creates_and_flushes_an_empty_file() {
        let server = FakeServer::start(vec![Reply::status(201), Reply::status(200)]);
        assert_eq!(
            client(&server).upload_bytes("i", "Files/e", b"").unwrap(),
            0
        );
        let requests = server.requests();
        assert_eq!(requests.len(), 2);
        assert_eq!(requests[1].target, "/ws/i/Files/e?action=flush&position=0");
    }

    #[test]
    fn reads_lists_and_deletes() {
        let server = FakeServer::start(vec![
            Reply::status(200).bytes(b"{\"a\":1}"),
            Reply::status(404)
                .header("x-ms-error-code", "PathNotFound")
                .json(r#"{"error":{"code":"PathNotFound","message":"missing"}}"#),
            Reply::status(200).header("x-ms-continuation", "c1").json(
                r#"{"paths":[{"name":"i/Files/d/a","contentLength":"3","isDirectory":"false"}]}"#,
            ),
            Reply::status(200).json(r#"{"paths":[{"name":"i/Files/d/sub","isDirectory":"true"}]}"#),
            Reply::status(200),
            Reply::status(404).header("x-ms-error-code", "PathNotFound"),
        ]);
        let onelake = client(&server);
        assert_eq!(
            onelake.read("i", "Files/d/a").unwrap().as_deref(),
            Some(&b"{\"a\":1}"[..])
        );
        assert_eq!(onelake.read("i", "Files/d/missing").unwrap(), None);
        let entries = onelake.list("i", "Files/d", false).unwrap().unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].content_length, 3);
        assert!(!entries[0].is_directory);
        assert!(entries[1].is_directory);
        assert!(onelake.delete("i", "Files/d", true).unwrap());
        assert!(!onelake.delete("i", "Files/d", true).unwrap());
        let requests = server.requests();
        assert_eq!(
            requests[2].target,
            "/ws?resource=filesystem&recursive=false&directory=i%2FFiles%2Fd"
        );
        assert_eq!(
            requests[3].target,
            "/ws?resource=filesystem&recursive=false&directory=i%2FFiles%2Fd&continuation=c1"
        );
        assert_eq!(requests[4].target, "/ws/i/Files/d?recursive=true");
    }

    #[test]
    fn a_listing_whose_continuation_tokens_cycle_ends() {
        let page = |token: &str| {
            Reply::status(200)
                .header("x-ms-continuation", token)
                .json(r#"{"paths":[]}"#)
        };
        let server = FakeServer::start(vec![page("a"), page("b"), page("a"), page("b")]);
        let error = client(&server).list("i", "Files/d", false).unwrap_err();
        assert!(
            error.to_string().contains("repeated a continuation token"),
            "{error}"
        );
        assert_eq!(server.requests().len(), 3);
    }
}
