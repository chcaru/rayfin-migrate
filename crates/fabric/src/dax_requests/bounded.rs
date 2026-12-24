//! Bounded DAX result transport and classification of complete evidence.

use std::time::{Duration, Instant};

use super::{ERROR_CODE, ERROR_MESSAGE, ExecuteDaxQueriesTransport};
use crate::Error;
use crate::arrow::{ArrowError, ArrowTable, BODY, BoundedTable, read_bounded};
use crate::dax::{DaxType, DaxValue};

/// Disposition of a bounded query, without private service text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum BoundedFailure {
    /// No result due to sign-in, throttling, transport or service failure.
    #[error("no result: sign-in, throttling, transport or service failure")]
    NotRun,
    /// Local deadline/size limit, unreadable IPC or only partial evidence.
    #[error("no complete readable result")]
    Incomplete,
    /// The engine returned a complete, verified refusal rowset.
    #[error("the engine refused the query")]
    Refused,
}

use BoundedFailure::{Incomplete, NotRun, Refused};

#[cfg(test)]
mod tests;

mod readiness;
pub use readiness::{ReadTable, ReadTableFailure};

impl ExecuteDaxQueriesTransport {
    /// Reads a bounded result only if the caller approves the actual serialized request.
    /// This opt-in path does not retry an app or count; its caller checks authority after each reply.
    ///
    /// # Errors
    /// A rejected wire binding is distinct from an accepted request's query disposition.
    pub fn bounded_table_checked(
        &self,
        text: &str,
        run_deadline: Instant,
        check: impl FnOnce(&crate::http::Request) -> bool,
    ) -> Result<Result<BoundedTable, BoundedFailure>, crate::attestation::RevisionMismatch> {
        let clock = self.client.clock();
        let deadline = run_deadline.min(clock.now() + Duration::from_secs(30));
        let response = self.client.send_checked_arrow(
            &self.workspace_id,
            &self.dataset_id,
            text,
            deadline,
            check,
        )?;
        Ok((|| {
            let response = response.map_err(|error| match error {
                Error::TimedOut { .. } | Error::IncompleteBody => Incomplete,
                _ => NotRun,
            })?;
            if clock.now() >= deadline {
                return Err(Incomplete);
            }
            match response.status {
                200 => {}
                206 => return Err(Incomplete),
                _ => return Err(NotRun),
            }
            let mut streams =
                read_bounded(&response.body, clock, deadline).map_err(|_| Incomplete)?;
            let last = streams.pop().ok_or(Incomplete)?;
            if let Some(error) = terminal_error(&last.table) {
                let earlier = streams.first().and_then(|s| terminal_error(&s.table));
                return Err(earlier.map_or(error, |_| Incomplete));
            }
            if !streams.is_empty() {
                return Err(Incomplete);
            }
            Ok(last)
        })())
    }

    /// Read one query result within the caller's deadline and the bounded path's 30-second
    /// request limit. Use a resident token provider: a synchronous provider cannot be
    /// interrupted while it is obtaining a token. This path does not attest the model or epoch.
    ///
    /// # Errors
    /// No result, incomplete evidence or a measured engine refusal.
    pub fn bounded_table(
        &self,
        text: &str,
        run_deadline: Instant,
    ) -> Result<BoundedTable, BoundedFailure> {
        self.bounded_table_reporting(text, run_deadline, |_| Incomplete)
    }

    fn bounded_table_reporting(
        &self,
        text: &str,
        run_deadline: Instant,
        invalid: impl FnOnce(ArrowError) -> BoundedFailure,
    ) -> Result<BoundedTable, BoundedFailure> {
        let clock = self.client.clock();
        let deadline = run_deadline.min(clock.now() + Duration::from_secs(30));
        let (_, response) = self
            .client
            .dax_request(&self.workspace_id, &self.dataset_id, text, |r| {
                r.bounded(deadline, BODY as u64)
            })
            .map_err(|error| match error {
                Error::TimedOut { .. } | Error::IncompleteBody => Incomplete,
                _ => NotRun,
            })?;
        if clock.now() >= deadline {
            return Err(Incomplete);
        }
        match response.status {
            200 => {}
            206 => return Err(Incomplete),
            _ => return Err(NotRun),
        }
        let mut streams = read_bounded(&response.body, clock, deadline).map_err(invalid)?;
        let last = streams.pop().ok_or(Incomplete)?;
        if let Some(error) = terminal_error(&last.table) {
            if streams
                .first()
                .is_some_and(|s| terminal_error(&s.table).is_some())
            {
                return Err(Incomplete);
            }
            return Err(error);
        }
        if !streams.is_empty() {
            return Err(Incomplete);
        }
        Ok(last)
    }
}

fn terminal_error(table: &ArrowTable) -> Option<BoundedFailure> {
    use DaxType::{Boolean, Int64, String};

    // The complete error schema in packages/kit/testdata/{refusal,statements-refusal}.arrow.b64.
    const FIELDS: [(&str, DaxType); 11] = [
        (ERROR_CODE, String),
        (ERROR_MESSAGE, String),
        ("ErrorDescription", String),
        ("ErrorType", Int64),
        ("IsPrimaryErrorCode", Boolean),
        ("StartLine", Int64),
        ("StartColumn", Int64),
        ("EndLine", Int64),
        ("EndColumn", Int64),
        ("LineOffset", Int64),
        ("TextLength", Int64),
    ];
    if !FIELDS.iter().any(|(name, _)| table.field(name).is_some()) {
        return None;
    }
    let measured_schema = table.fields.len() == FIELDS.len()
        && table
            .fields
            .iter()
            .zip(FIELDS)
            .all(|(field, (name, ty))| field.name == name && field.data_type == ty);
    let measured_refusal = measured_schema
        && matches!(table.rows.as_slice(),
        [row] if matches!(row.as_slice(),
            [DaxValue::String(code), DaxValue::String(message), DaxValue::String(description),
             DaxValue::Int64(1), DaxValue::Boolean(true), positions @ ..]
                if code == "3241804130" && !message.trim().is_empty() && !description.trim().is_empty()
                    && positions.iter().all(|p| matches!(p, DaxValue::Int64(_)))
        ));
    Some(if measured_refusal {
        Refused
    } else {
        Incomplete
    })
}
