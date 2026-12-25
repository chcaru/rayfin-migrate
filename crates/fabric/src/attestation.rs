//! Opt-in metadata reads for Power BI report attestation.
//! Reads without a session need a token provider that answers at once: their lookup cannot
//! be interrupted. Session reads use an Azure CLI lookup that can be stopped.

use std::time::Instant;

use serde::de::DeserializeOwned;

use crate::http::{Method, Request, Response};
use crate::{Audience, Error, HttpClient};

const METADATA_BODY_LIMIT: u64 = 16 * 1024 * 1024;

pub(crate) fn definition_request(
    http: &HttpClient,
    method: Method,
    url: String,
    deadline: Instant,
) -> Result<Response, RevisionMismatch> {
    let request =
        Request::new(method, url, Audience::Fabric).bounded(deadline, METADATA_BODY_LIMIT);
    let request = if matches!(method, Method::Post) {
        request.bytes(Vec::new())
    } else {
        request
    };
    let response = http
        .without_retries()
        .send_any_status(&request)
        .map_err(|error| {
            RevisionMismatch::new(match error {
                Error::TimedOut { .. } => Cause::Deadline,
                Error::IncompleteBody => Cause::IncompleteBody,
                Error::Token { .. } => Cause::Token,
                _ => Cause::Transport,
            })
        })?;
    before_deadline(http, deadline)?;
    Ok(response)
}

/// Why a read could not supply evidence, without IDs, tokens or reply text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Cause {
    /// A selector was invalid or decoded metadata failed an evidence check.
    Evidence,
    /// The caller's deadline passed.
    Deadline,
    /// The bounded response was too large or could not be read in full.
    IncompleteBody,
    /// The service did not return HTTP 200.
    Status(u16),
    /// The body was not valid for the expected response shape.
    InvalidReply,
    /// No access token could be obtained.
    Token,
    /// Azure CLI could not be started.
    NoCli,
    /// A transport error prevented the request or reply.
    Transport,
}

/// Required revision evidence could not be established. This is not proof of non-publication.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("revisionMismatch")]
pub struct RevisionMismatch {
    /// The read that failed, or `None` for a selector rejected before a read.
    pub read: Option<&'static str>,
    /// The reason the read or selector could not establish evidence.
    pub cause: Cause,
}

impl RevisionMismatch {
    pub(crate) const fn new(cause: Cause) -> Self {
        Self { read: None, cause }
    }

    pub(crate) fn during<T>(
        read: &'static str,
        run: impl FnOnce() -> Result<T, Self>,
    ) -> Result<T, Self> {
        run().map_err(|error| Self {
            read: Some(read),
            ..error
        })
    }
}

/// A checked non-nil GUID, represented in lower-case hyphenated form.
#[derive(Clone, PartialEq, Eq)]
pub struct Guid(String);

impl Guid {
    /// Validates a selector or authority-relevant readback without repairing it.
    ///
    /// # Errors
    /// The ID is nil or not exactly ASCII hexadecimal in hyphenated GUID form.
    pub fn parse(text: &str) -> Result<Self, RevisionMismatch> {
        if text.len() != 36
            || !text.bytes().enumerate().all(|(i, b)| match i {
                8 | 13 | 18 | 23 => b == b'-',
                _ => b.is_ascii_hexdigit(),
            })
            || !text.bytes().any(|b| b != b'-' && b != b'0')
        {
            return Err(RevisionMismatch::new(Cause::Evidence));
        }
        Ok(Self(text.to_ascii_lowercase()))
    }

    /// The checked value for comparison and URL construction.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The workspace, report and bound model selected for the reads.
pub struct Target {
    workspace: Guid,
    report: Guid,
    model: Guid,
}

impl Target {
    /// Canonical addresses checked before this target was constructed.
    #[must_use]
    pub fn ids(&self) -> [&str; 3] {
        [&self.workspace, &self.report, &self.model].map(Guid::as_str)
    }

    /// Checks the closed short or expanded PBIR connection string against the selected IDs.
    /// Both names must come from the independently checked workspace and model.
    pub fn matches_connection(&self, connection: &str, workspace: &str, catalog: &str) -> bool {
        let mut keys = 0;
        connection.split(';').all(|field| {
            let Some((key, value)) = field.split_once('=') else { return false; };
            #[rustfmt::skip]
            let bit = match key.to_ascii_lowercase().as_str() {
                "semanticmodelid" if Guid::parse(value).is_ok_and(|id| id == self.model) => 1,
                "data source" if !workspace.is_empty()
                    && value.strip_prefix("powerbi://api.powerbi.com/v1.0/myorg/") == Some(workspace) => 2,
                "initial catalog" if !catalog.is_empty() && value == catalog => 4,
                "integrated security" if value == "ClaimsToken" => 8,
                _ => return false,
            };
            let unique = keys & bit == 0;
            keys |= bit;
            unique
        }) && matches!(keys, 1 | 15)
    }

    /// Checks all three selectors before any request can be constructed.
    ///
    /// # Errors
    /// Any selector is not a non-nil GUID.
    pub fn parse(workspace: &str, report: &str, model: &str) -> Result<Self, RevisionMismatch> {
        Ok(Self {
            workspace: Guid::parse(workspace)?,
            report: Guid::parse(report)?,
            model: Guid::parse(model)?,
        })
    }

    pub(crate) fn workspace(&self) -> &Guid {
        &self.workspace
    }

    pub(crate) fn item(&self, kind: ItemKind) -> &Guid {
        match kind {
            ItemKind::Report => &self.report,
            ItemKind::SemanticModel => &self.model,
        }
    }
}

/// The required Fabric item kind.
#[derive(Clone, Copy)]
pub enum ItemKind {
    /// A Power BI report.
    Report,
    /// A semantic model.
    SemanticModel,
}

impl ItemKind {
    pub(crate) fn item_type(self) -> &'static str {
        match self {
            Self::Report => "Report",
            Self::SemanticModel => "SemanticModel",
        }
    }
}

pub(crate) fn evidence(condition: bool) -> Result<(), RevisionMismatch> {
    condition
        .then_some(())
        .ok_or(RevisionMismatch::new(Cause::Evidence))
}

pub(crate) fn before_deadline(
    http: &HttpClient,
    deadline: Instant,
) -> Result<(), RevisionMismatch> {
    (http.clock().now() < deadline)
        .then_some(())
        .ok_or(RevisionMismatch::new(Cause::Deadline))
}

pub(crate) fn request(
    http: &HttpClient,
    audience: Audience,
    url: String,
    deadline: Instant,
) -> Result<Response, RevisionMismatch> {
    before_deadline(http, deadline)?;
    let response = http
        .send_any_status(
            &Request::new(Method::Get, url, audience).bounded(deadline, METADATA_BODY_LIMIT),
        )
        .map_err(|error| {
            RevisionMismatch::new(match error {
                Error::TimedOut { .. } => Cause::Deadline,
                Error::IncompleteBody => Cause::IncompleteBody,
                Error::Token { .. } => Cause::Token,
                _ => Cause::Transport,
            })
        })?;
    before_deadline(http, deadline)?;
    Ok(response)
}

pub(crate) fn decode<T: DeserializeOwned>(
    http: &HttpClient,
    response: &Response,
    deadline: Instant,
) -> Result<T, RevisionMismatch> {
    if response.status != 200 {
        return Err(RevisionMismatch::new(Cause::Status(response.status)));
    }
    let value = response
        .json("revision evidence")
        .map_err(|_| RevisionMismatch::new(Cause::InvalidReply))?;
    before_deadline(http, deadline)?;
    Ok(value)
}

use crate::http::{ReadFailure, ReadSession};

pub(crate) fn ready_now(session: &ReadSession) -> Result<(), RevisionMismatch> {
    if session.clock().now() >= session.deadline() {
        return Err(RevisionMismatch::new(Cause::Deadline));
    }
    Ok(())
}

pub(crate) fn ready_read(
    session: &ReadSession,
    method: Method,
    audience: Audience,
    url: String,
) -> Result<Response, RevisionMismatch> {
    ready_response(
        session,
        session.read(
            &Request::new(method, url, audience).bounded(session.deadline(), METADATA_BODY_LIMIT),
        ),
    )
}

pub(crate) fn ready_follow(
    session: &ReadSession,
    url: String,
) -> Result<Response, RevisionMismatch> {
    let request = Request::new(Method::Get, url, Audience::Fabric);
    ready_response(session, session.follow(&request))
}

fn ready_response(
    session: &ReadSession,
    response: Result<Response, ReadFailure>,
) -> Result<Response, RevisionMismatch> {
    // Quota cleanup can finish after the deadline, even when the response arrived in time.
    let response = response.map_err(|error| {
        RevisionMismatch::new(match error {
            ReadFailure::Deadline => Cause::Deadline,
            ReadFailure::Status { status, .. } => Cause::Status(status),
            ReadFailure::Incomplete => Cause::IncompleteBody,
            ReadFailure::NoCli => Cause::NoCli,
            ReadFailure::Token => Cause::Token,
            ReadFailure::TokenBusy => Cause::Evidence,
            _ => Cause::Transport,
        })
    })?;
    ready_now(session)?;
    Ok(response)
}

pub(crate) fn ready_decode<T: DeserializeOwned>(
    session: &ReadSession,
    response: &Response,
) -> Result<T, RevisionMismatch> {
    if response.status != 200 {
        return Err(RevisionMismatch::new(Cause::Status(response.status)));
    }
    if response.body.iter().find(|b| !b.is_ascii_whitespace()) != Some(&b'{') {
        return Err(RevisionMismatch::new(Cause::InvalidReply));
    }
    let value = response
        .json("revision evidence")
        .map_err(|_| RevisionMismatch::new(Cause::InvalidReply))?;
    ready_now(session)?;
    Ok(value)
}

#[cfg(test)]
mod tests;
