use super::{
    BODY, BoundedTable, DaxValue, Duration, ExecuteDaxQueriesTransport, Instant, read_bounded,
    terminal_error,
};
use crate::Audience;
use crate::http::{Method, ReadFailure, ReadSession, Request};

/// A complete bounded query result and the deadline that also applies to its projection.
#[derive(Debug)]
pub struct ReadTable {
    /// Strictly decoded Arrow data.
    pub table: BoundedTable,
    /// The earlier of the run deadline and the query's 30-second deadline.
    pub deadline: Instant,
}

/// Why an opted-in query did not yield a usable table.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ReadTableFailure {
    /// A transport disposition, without private body text.
    #[error(transparent)]
    Read(#[from] ReadFailure),
    /// The complete terminal rowset has the measured refusal shape and code.
    /// This is not a verdict without a separate revision check.
    #[error("the engine refused the query")]
    Refused,
}

impl ExecuteDaxQueriesTransport {
    /// Reads one bounded Arrow query with retry eligibility for an ordinary read.
    ///
    /// # Errors
    /// The request, deadline or response did not supply a complete verified layout.
    pub fn readiness_table(
        &self,
        session: &ReadSession,
        text: &str,
    ) -> Result<ReadTable, ReadTableFailure> {
        self.readiness_query(session, text, |_| true, true)
    }

    /// Reads a bounded Arrow query only after approval of its actual wire request, with no replay.
    ///
    /// # Errors
    /// An inadmissible query or a reply without a usable result; a refusal is not an attested verdict.
    pub fn readiness_table_checked(
        &self,
        session: &ReadSession,
        text: &str,
        approve: impl FnOnce(&Request) -> bool,
    ) -> Result<ReadTable, ReadTableFailure> {
        self.readiness_query(session, text, approve, false)
    }

    fn readiness_query(
        &self,
        session: &ReadSession,
        text: &str,
        approve: impl FnOnce(&Request) -> bool,
        retry: bool,
    ) -> Result<ReadTable, ReadTableFailure> {
        let clock = session.clock();
        let started = clock.now();
        let deadline = session.deadline().min(started + Duration::from_secs(30));
        let answer = self.readiness_until(session, text, approve, retry, deadline);
        session.record_query(started);
        answer
    }

    fn readiness_until(
        &self,
        session: &ReadSession,
        text: &str,
        approve: impl FnOnce(&Request) -> bool,
        retry: bool,
        deadline: Instant,
    ) -> Result<ReadTable, ReadTableFailure> {
        let request = Request::new(
            Method::Post,
            self.client
                .dataset_url(&self.workspace_id, &self.dataset_id, "executeDaxQueries"),
            Audience::PowerBi,
        )
        .json(&serde_json::json!({ "query": text }))
        .map_err(|_| ReadFailure::Binding)?
        .header("Accept", "application/vnd.apache.arrow.stream")
        .idempotent();
        if !approve(&request) {
            return Err(ReadFailure::Binding.into());
        }
        let quota = self
            .client
            .dax_queries_quota()
            .ok_or(ReadFailure::Binding)?;
        let reply = session
            .send(&request.quota(quota.clone()), deadline, BODY, retry)
            .map_err(|why| match why {
                ReadFailure::Status { status: 206, .. } => ReadFailure::Incomplete,
                other => other,
            })?;
        if reply.status != 200 {
            return Err(ReadFailure::Status {
                status: reply.status,
                retry_after: reply.retry_after(),
            }
            .into());
        }
        let table = ready_table(&reply.body, session.clock(), deadline)?;
        Ok(ReadTable { table, deadline })
    }
}

pub(super) fn ready_table(
    bytes: &[u8],
    clock: &dyn crate::http::Clock,
    deadline: Instant,
) -> Result<BoundedTable, ReadTableFailure> {
    let decoded = read_bounded(bytes, clock, deadline);
    if clock.now() >= deadline {
        return Err(ReadFailure::Deadline.into());
    }
    let mut streams = decoded.map_err(|_| ReadFailure::Incomplete)?;
    let last = streams.pop().ok_or(ReadFailure::Incomplete)?;
    let mut year_zero = false;
    for cell in streams
        .iter()
        .chain([&last])
        .flat_map(|s| s.table.rows.iter().flatten())
    {
        year_zero |= matches!(cell, DaxValue::DateTime(value) if value.starts_with("0000-"));
    }
    if clock.now() >= deadline {
        return Err(ReadFailure::Deadline.into());
    }
    if year_zero {
        return Err(ReadFailure::Incomplete.into());
    }
    if let Some(error) = terminal_error(&last.table) {
        return Err(
            if error == super::Refused && streams.iter().all(|s| terminal_error(&s.table).is_none())
            {
                ReadTableFailure::Refused
            } else {
                ReadFailure::Incomplete.into()
            },
        );
    }
    if !streams.is_empty() {
        return Err(ReadFailure::Incomplete.into());
    }
    Ok(last)
}
