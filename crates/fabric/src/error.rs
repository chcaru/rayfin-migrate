//! Errors of the Fabric client.

use std::fmt;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::capacity::Refusal;

/// Why a Fabric or OneLake call failed.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// An opted-in bounded request did not receive a complete response body.
    #[error("the bounded response body could not be read in full")]
    IncompleteBody,
    /// The service answered with an error status.
    #[error("{0}")]
    Api(Box<ApiError>),
    /// The request could not be sent or the response could not be read (DNS, TLS, connection,
    /// timeout).
    #[error("{method} {url}: {message}")]
    Transport {
        /// The HTTP method.
        method: String,
        /// The URL, without the query string.
        url: String,
        /// What went wrong.
        message: String,
    },
    /// No access token could be obtained.
    #[error("cannot get an access token for {audience}: {message}")]
    Token {
        /// The audience (resource) the token was requested for.
        audience: String,
        /// What went wrong. Never contains a token.
        message: String,
    },
    /// The service answered successfully, but not in the documented shape.
    #[error("unexpected response from {context}: {message}")]
    UnexpectedResponse {
        /// The call, for example `GET /v1/workspaces/{id}/items`.
        context: String,
        /// What was wrong.
        message: String,
    },
    /// A long-running operation ended in the `Failed` state.
    #[error("long-running operation {operation_id} failed: {}", describe(error.as_deref()))]
    OperationFailed {
        /// The operation id.
        operation_id: String,
        /// The error reported by the service, if any.
        error: Option<Box<ServiceError>>,
    },
    /// A job instance ended in a state other than `Completed`.
    #[error("job instance {job_instance_id} ended as {status}: {}", describe(failure.as_deref()))]
    JobFailed {
        /// The job instance id.
        job_instance_id: String,
        /// The final status, for example `Failed` or `Cancelled`.
        status: String,
        /// The failure reason reported by the service, if any.
        failure: Option<Box<ServiceError>>,
    },
    /// Waiting for a submitted job failed (its status could not be read, or it did not finish
    /// in time), and the job did not finish: it was cancelled, or it may still be running. The
    /// job was settled before this error was returned, so that the caller never gives up a lane
    /// while the job still runs unwatched ([`crate::FabricClient::run_notebook_to_end`]); a job
    /// that turned out to have ended gives the outcome a normal wait gives instead.
    /// [`JobWaitFailure::settled`] says which.
    #[error("{0}")]
    JobWaitFailed(Box<JobWaitFailure>),
    /// The process that submitted the job is no longer waiting for it.
    #[error("the run that started it (process {pid}) ended without waiting for it")]
    OrphanedJob {
        /// The process id recorded when the job was submitted.
        pid: u32,
    },
    /// Waiting for an operation or a job exceeded the timeout.
    #[error("{what} did not finish within {} s", waited.as_secs())]
    Timeout {
        /// What was awaited.
        what: String,
        /// How long the client waited.
        waited: Duration,
    },
    /// A request did not get its answer within its time limit ([`crate::http::Request::time_limit`],
    /// or the client's default), counting every attempt and every pause between them. The
    /// request is not tried again: the limit is spent.
    #[error("{method} {url}: no answer within the time limit of {} s ({attempts} attempt{})", limit.as_secs(), if *attempts == 1 { "" } else { "s" })]
    TimedOut {
        /// The HTTP method.
        method: String,
        /// The URL, without the query string.
        url: String,
        /// The limit that was spent.
        limit: Duration,
        /// The attempts made, the last one cut off by the limit.
        attempts: u32,
    },
    /// Reading the content to upload failed.
    #[error("cannot read the content to upload: {0}")]
    Io(#[from] std::io::Error),
    /// An argument is not acceptable, for example an item name without the required prefix.
    #[error("invalid argument: {0}")]
    InvalidArgument(String),
    /// The identity lacks the workspace role a call needs (`InsufficientWorkspaceRole`). Never
    /// answered by doing something weaker in its place.
    #[error(
        "{action} needs the workspace role {role}, which this identity does not have; nothing \
         was deleted. The service answered: {last}"
    )]
    RoleRequired {
        /// What was refused.
        action: String,
        /// The role it needs.
        role: &'static str,
        /// The service's answer.
        last: Box<Error>,
    },
    /// The capacity refused a request for lack of capacity, and waiting for it is over (see
    /// [`crate::capacity`]).
    #[error("{}", refused(what, *refusal, *refusals, *waited, *max_wait, last))]
    CapacityRefused {
        /// What was refused, for example "the derive notebook job".
        what: String,
        /// The last refusal.
        refusal: Refusal,
        /// How many attempts were refused.
        refusals: usize,
        /// How long was spent waiting.
        waited: Duration,
        /// The bound on the wait, when waiting could help.
        max_wait: Option<Duration>,
        /// The last refused attempt's error.
        last: Box<Error>,
    },
}

/// A job whose wait failed, and what became of it ([`Error::JobWaitFailed`]).
#[derive(Debug)]
#[non_exhaustive]
pub struct JobWaitFailure {
    /// What the job is, for example "the derive notebook job".
    pub what: String,
    /// The workspace the job runs in.
    pub workspace_id: String,
    /// The item the job runs for.
    pub item_id: String,
    /// The job instance id.
    pub job_instance_id: String,
    /// Why the wait did not finish: a timeout, a status poll error or an orphaned job.
    pub cause: Error,
    /// What became of the job.
    pub settled: JobSettlement,
}

impl fmt::Display for JobWaitFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}; {} (job instance {}) {}",
            self.cause,
            self.what,
            self.job_instance_id,
            self.settled
                .describe(&self.workspace_id, &self.item_id, &self.job_instance_id)
        )
    }
}

/// What became of a job that did not finish after waiting for it failed
/// ([`Error::JobWaitFailed`]).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum JobSettlement {
    /// It was cancelled, and its status was then read as `Cancelled`.
    Cancelled,
    /// Its status was not read final within the wait for the cancel, so it may still be
    /// running and holding the capacity: a person has to stop it.
    MayBeRunning {
        /// Why the cancel request failed; `None` when the service accepted it.
        cancel_error: Option<String>,
        /// The last status read, when one was.
        last_status: Option<String>,
        /// Why the last status poll failed, when it did (a token that expired during the wait
        /// reads differently from a job instance that is gone).
        last_error: Option<String>,
        /// How long its status was polled after the cancel.
        waited: Duration,
    },
}

impl JobSettlement {
    fn describe(&self, workspace_id: &str, item_id: &str, job_instance_id: &str) -> String {
        match self {
            Self::Cancelled => "was cancelled, and its status then read Cancelled".to_owned(),
            Self::MayBeRunning {
                cancel_error,
                last_status,
                last_error,
                waited,
            } => {
                let cancel = cancel_error.as_ref().map_or_else(
                    || "the cancel was accepted".to_owned(),
                    |e| format!("cancelling it failed ({e})"),
                );
                let last = match (last_status, last_error) {
                    (Some(status), None) => format!("its status last read {status}"),
                    (Some(status), Some(error)) => {
                        format!("its status last read {status}, then could not be read ({error})")
                    }
                    (None, Some(error)) => format!("its status could not be read ({error})"),
                    (None, None) => "its status was not read".to_owned(),
                };
                format!(
                    "may still be running: {cancel}, and {} s later {last}. Stop it by hand \
                     before the next Spark job on this capacity: in the workspace's monitoring \
                     hub, or POST /v1/workspaces/{workspace_id}/items/{item_id}/jobs/instances/\
                     {job_instance_id}/cancel",
                    waited.as_secs()
                )
            }
        }
    }
}

fn refused(
    what: &str,
    refusal: Refusal,
    refusals: usize,
    waited: Duration,
    max_wait: Option<Duration>,
    last: &Error,
) -> String {
    match max_wait {
        Some(max) => format!(
            "the capacity refused {what} {refusals} time{} over {} s: {} ({}), and the wait \
             is bounded at {} s; {}. The last answer: {last}",
            if refusals == 1 { "" } else { "s" },
            waited.as_secs(),
            refusal.meaning(),
            refusal.code(),
            max.as_secs(),
            refusal.advice(),
        ),
        None => format!(
            "the capacity refused {what}: {} ({}), which waiting does not change; {}. The last \
             answer: {last}",
            refusal.meaning(),
            refusal.code(),
            refusal.advice(),
        ),
    }
}

impl Error {
    /// The HTTP status, when the service answered with an error status.
    #[must_use]
    pub fn status(&self) -> Option<u16> {
        match self {
            Self::Api(api) => Some(api.status),
            _ => None,
        }
    }

    /// Whether a create call that failed this way may nevertheless have taken effect, so the
    /// caller must look the item up before trying again.
    #[must_use]
    pub fn outcome_unknown(&self) -> bool {
        match self {
            Self::Api(api) => api.status >= 500,
            Self::Transport { .. } | Self::Timeout { .. } | Self::TimedOut { .. } => true,
            _ => false,
        }
    }
}

fn describe(error: Option<&ServiceError>) -> String {
    error.map_or_else(|| "no details".to_owned(), ToString::to_string)
}

/// An error status from the service, with everything it said about it.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ApiError {
    /// The HTTP method.
    pub method: String,
    /// The URL, without the query string.
    pub url: String,
    /// The HTTP status.
    pub status: u16,
    /// The service's error code (`errorCode` for Fabric, `error.code` or the `x-ms-error-code`
    /// header for OneLake).
    pub error_code: Option<String>,
    /// The service's message.
    pub message: Option<String>,
    /// The request id (`requestId` header, `x-ms-request-id` header, or the body field).
    pub request_id: Option<String>,
    /// Further details, as `code: message` strings.
    pub details: Vec<String>,
    /// The `Retry-After` header, in seconds.
    pub retry_after: Option<u64>,
}

impl fmt::Display for ApiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}: HTTP {}", self.method, self.url, self.status)?;
        if let Some(code) = &self.error_code {
            write!(f, " {code}")?;
        }
        if let Some(message) = &self.message {
            write!(f, ": {message}")?;
        }
        for detail in &self.details {
            write!(f, "; {detail}")?;
        }
        if let Some(request_id) = &self.request_id {
            write!(f, " (request id {request_id})")?;
        }
        Ok(())
    }
}

/// The error object of the Fabric REST API (`ErrorResponse`), also used inside operation states
/// and job instances.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct ServiceError {
    /// The error code.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_code: Option<String>,
    /// The message.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// The request id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    /// Further details.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub more_details: Vec<ServiceErrorDetail>,
}

/// One entry of [`ServiceError::more_details`].
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct ServiceErrorDetail {
    /// The error code.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_code: Option<String>,
    /// The message.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

impl fmt::Display for ServiceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let code = self.error_code.as_deref().unwrap_or("UnknownError");
        write!(f, "{code}")?;
        if let Some(message) = &self.message {
            write!(f, ": {message}")?;
        }
        for detail in &self.more_details {
            write!(
                f,
                "; {}: {}",
                detail.error_code.as_deref().unwrap_or("-"),
                detail.message.as_deref().unwrap_or("-")
            )?;
        }
        if let Some(request_id) = &self.request_id {
            write!(f, " (request id {request_id})")?;
        }
        Ok(())
    }
}
