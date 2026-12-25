use std::cell::Cell;

use rfm_fabric::{
    attestation::{Cause, RevisionMismatch},
    dax_requests::ReadTableFailure,
    http::{ReadCounts, ReadFailure},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::power_bi) enum Hold {
    NoCli,
    SignedOut,
    Denied,
    Deadline,
    Unsupported,
    LocalProject,
    CaptureUnusable,
    CaptureAge,
    Changed,
    Unavailable,
    Paused,
}

impl Hold {
    pub(in crate::power_bi) fn line(self) -> &'static str {
        match self {
            Self::NoCli => "Azure CLI not available",
            Self::SignedOut => "not signed in",
            Self::Denied => "not permitted",
            Self::Deadline => "time limit",
            Self::Unsupported => "project not supported",
            Self::LocalProject => "local project differs from the published copy",
            Self::CaptureUnusable => "capture cannot be used",
            Self::CaptureAge => "capture is older than the published data",
            Self::Changed => "changed during the run",
            Self::Unavailable => "service evidence unavailable",
            Self::Paused => "query quota is paused",
        }
    }

    fn attestation(cause: Cause) -> Self {
        match cause {
            Cause::NoCli => Self::NoCli,
            Cause::Token | Cause::Status(401) => Self::SignedOut,
            Cause::Status(403) => Self::Denied,
            Cause::Deadline => Self::Deadline,
            _ => Self::Unavailable,
        }
    }
}

#[derive(Clone, Default)]
pub(in crate::power_bi) struct Notes(Cell<Option<Hold>>);

impl Notes {
    pub(in crate::power_bi) fn keep(&self, cause: Hold) {
        if self.0.get().is_none() {
            self.0.set(Some(cause));
        }
    }

    pub(super) fn read<T>(&self, result: Result<T, RevisionMismatch>) -> Option<T> {
        result
            .inspect_err(|error| self.keep(Hold::attestation(error.cause)))
            .ok()
    }

    pub(super) fn query(&self, error: &ReadTableFailure) {
        if let ReadTableFailure::Read(error) = error {
            self.keep(match error {
                ReadFailure::NoCli => Hold::NoCli,
                ReadFailure::Token | ReadFailure::Status { status: 401, .. } => Hold::SignedOut,
                ReadFailure::Status { status: 403, .. } => Hold::Denied,
                ReadFailure::Deadline => Hold::Deadline,
                ReadFailure::PendingQuota { .. } | ReadFailure::NotRun => Hold::Paused,
                _ => Hold::Unavailable,
            });
        }
    }

    pub(super) fn unchanged(&self, same: bool) -> bool {
        if !same {
            self.keep(Hold::Changed);
        }
        same
    }

    pub(in crate::power_bi) fn lines(&self, counts: &ReadCounts, mut emit: impl FnMut(&str)) {
        if let Some(first) = self.0.get() {
            emit(first.line());
        }
        emit(&format!(
            "Power BI comparison: base requests {} (DAX {}), definition follow-ups {}, \
             definition requests sent {}, definition replies {}, operations accepted {}, \
             operations finished {}, metadata retries {}, query retries {}, \
             quota wait {} ms, slowest query {} ms, elapsed {} ms",
            counts.base,
            counts.dax,
            counts.follows,
            counts.definitions,
            counts.replies,
            counts.accepted,
            counts.finished,
            counts.metadata_retries,
            counts.query_retries,
            counts.quota_ms,
            counts.slowest_ms,
            counts.elapsed_ms,
        ));
    }
}

#[test]
fn typed_holds_keep_auth_access_timeout_pause_and_drift_distinct() {
    for (cause, expected) in [
        (Cause::NoCli, Hold::NoCli),
        (Cause::Token, Hold::SignedOut),
        (Cause::Status(401), Hold::SignedOut),
        (Cause::Status(403), Hold::Denied),
        (Cause::Deadline, Hold::Deadline),
        (Cause::Transport, Hold::Unavailable),
        (Cause::IncompleteBody, Hold::Unavailable),
    ] {
        let notes = Notes::default();
        assert!(
            notes
                .read::<()>(Err(RevisionMismatch {
                    cause,
                    read: Some("private-sentinel"),
                }))
                .is_none()
        );
        assert_eq!(notes.0.get(), Some(expected));
    }
    for (failure, expected) in [
        (ReadFailure::NoCli, Hold::NoCli),
        (ReadFailure::Token, Hold::SignedOut),
        (
            ReadFailure::Status {
                status: 401,
                retry_after: None,
            },
            Hold::SignedOut,
        ),
        (ReadFailure::Deadline, Hold::Deadline),
        (ReadFailure::NotRun, Hold::Paused),
        (
            ReadFailure::PendingQuota {
                path: "private-sentinel".into(),
                already_sent: false,
            },
            Hold::Paused,
        ),
    ] {
        let notes = Notes::default();
        notes.query(&failure.clone().into());
        notes.unchanged(false);
        assert_eq!(notes.0.get(), Some(expected), "query cause for {failure:?}");
    }
    for (cause, text) in [
        (Hold::NoCli, "Azure CLI not available"),
        (Hold::SignedOut, "not signed in"),
        (Hold::Unsupported, "project not supported"),
        (Hold::CaptureUnusable, "capture cannot be used"),
        (Hold::Paused, "query quota is paused"),
        (
            Hold::LocalProject,
            "local project differs from the published copy",
        ),
        (Hold::CaptureAge, "capture is older than the published data"),
    ] {
        assert_eq!(cause.line(), text);
    }
}

#[test]
fn each_count_prints_under_its_own_label() {
    let counts = ReadCounts {
        base: 1,
        dax: 2,
        follows: 3,
        definitions: 4,
        replies: 5,
        accepted: 6,
        finished: 7,
        retries: 99,
        metadata_retries: 8,
        query_retries: 9,
        quota_ms: 10,
        slowest_ms: 11,
        elapsed_ms: 12,
    };
    let mut lines = vec![];
    Notes::default().lines(&counts, |line| lines.push(line.to_owned()));
    assert_eq!(
        lines,
        [
            "Power BI comparison: base requests 1 (DAX 2), definition follow-ups 3, \
              definition requests sent 4, definition replies 5, operations accepted 6, \
              operations finished 7, metadata retries 8, query retries 9, \
              quota wait 10 ms, slowest query 11 ms, elapsed 12 ms"
        ]
    );
}
