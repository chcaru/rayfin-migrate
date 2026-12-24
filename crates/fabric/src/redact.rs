//! Replacing workspace, item and other identifiers in text before it is reported.
//!
//! Service error messages carry URLs, and URLs carry workspace and item ids. Every string a
//! command reports passes through a [`Redactor`] so that reports and logs hold placeholders
//! such as `<workspace-id>` instead. (`stage` keeps its own private copy of this type.)

use crate::error::{Error, JobSettlement, ServiceError};

/// Replaces known identifiers with placeholders.
#[derive(Debug, Clone, Default)]
pub struct Redactor {
    pairs: Vec<(String, String)>,
}

impl Redactor {
    /// An empty redactor.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Replaces `id` with `placeholder` from now on. Ids shorter than 8 characters are
    /// ignored: service ids are GUIDs, and a short id would match ordinary words.
    pub fn add(&mut self, id: &str, placeholder: &str) {
        if id.len() >= 8 && !self.pairs.iter().any(|(known, _)| known == id) {
            self.pairs.push((id.to_owned(), placeholder.to_owned()));
            // Longer ids first, so an id that contains another is replaced whole.
            self.pairs
                .sort_by(|a, b| b.0.len().cmp(&a.0.len()).then(a.0.cmp(&b.0)));
        }
    }

    /// `text` with every known id replaced, compared case-insensitively for ASCII (GUIDs come
    /// back from the service in either case).
    #[must_use]
    pub fn text(&self, text: &str) -> String {
        let mut out = text.to_owned();
        for (id, placeholder) in &self.pairs {
            out = replace_ascii_case_insensitive(&out, id, placeholder);
        }
        out
    }

    /// `error` with every known id replaced in its text, keeping its variant and status.
    #[must_use]
    pub fn error(&self, error: Error) -> Error {
        let t = |s: String| self.text(&s);
        let o = |s: Option<String>| s.map(|s| self.text(&s));
        let service = |e: Option<Box<ServiceError>>| {
            e.map(|mut e| {
                e.message = o(e.message.take());
                for detail in &mut e.more_details {
                    detail.message = o(detail.message.take());
                }
                e
            })
        };
        match error {
            Error::Api(mut api) => {
                api.url = t(std::mem::take(&mut api.url));
                api.message = o(api.message.take());
                api.details = api.details.into_iter().map(t).collect();
                Error::Api(api)
            }
            Error::Transport {
                method,
                url,
                message,
            } => Error::Transport {
                method,
                url: t(url),
                message: t(message),
            },
            Error::Token { audience, message } => Error::Token {
                audience,
                message: t(message),
            },
            Error::UnexpectedResponse { context, message } => Error::UnexpectedResponse {
                context: t(context),
                message: t(message),
            },
            Error::OperationFailed {
                operation_id,
                error,
            } => Error::OperationFailed {
                operation_id,
                error: service(error),
            },
            Error::JobFailed {
                job_instance_id,
                status,
                failure,
            } => Error::JobFailed {
                job_instance_id,
                status,
                failure: service(failure),
            },
            Error::Timeout { what, waited } => Error::Timeout {
                what: t(what),
                waited,
            },
            Error::JobWaitFailed(mut failure) => {
                failure.what = t(std::mem::take(&mut failure.what));
                failure.workspace_id = t(std::mem::take(&mut failure.workspace_id));
                failure.item_id = t(std::mem::take(&mut failure.item_id));
                let cause =
                    std::mem::replace(&mut failure.cause, Error::InvalidArgument(String::new()));
                failure.cause = self.error(cause);
                if let JobSettlement::MayBeRunning {
                    cancel_error,
                    last_error,
                    ..
                } = &mut failure.settled
                {
                    *cancel_error = o(cancel_error.take());
                    *last_error = o(last_error.take());
                }
                Error::JobWaitFailed(failure)
            }
            Error::TimedOut {
                method,
                url,
                limit,
                attempts,
            } => Error::TimedOut {
                method,
                url: t(url),
                limit,
                attempts,
            },
            Error::InvalidArgument(message) => Error::InvalidArgument(t(message)),
            Error::CapacityRefused {
                what,
                refusal,
                refusals,
                waited,
                max_wait,
                last,
            } => Error::CapacityRefused {
                what,
                refusal,
                refusals,
                waited,
                max_wait,
                last: Box::new(self.error(*last)),
            },
            Error::RoleRequired { action, role, last } => Error::RoleRequired {
                action,
                role,
                last: Box::new(self.error(*last)),
            },
            other @ (Error::Io(_) | Error::OrphanedJob { .. } | Error::IncompleteBody) => other,
        }
    }
    /// Redacts every string inside a JSON value, in place.
    pub fn value(&self, value: &mut serde_json::Value) {
        match value {
            serde_json::Value::String(s) => *s = self.text(s),
            serde_json::Value::Array(items) => items.iter_mut().for_each(|v| self.value(v)),
            serde_json::Value::Object(map) => map.values_mut().for_each(|v| self.value(v)),
            _ => {}
        }
    }
}

fn replace_ascii_case_insensitive(haystack: &str, needle: &str, with: &str) -> String {
    if needle.is_empty() {
        return haystack.to_owned();
    }
    let lower_hay = haystack.to_ascii_lowercase();
    let lower_needle = needle.to_ascii_lowercase();
    let mut out = String::with_capacity(haystack.len());
    let mut last = 0;
    // ASCII lowercasing keeps byte offsets, so matches in the folded copy are valid in the
    // original.
    for (start, _) in lower_hay.match_indices(&lower_needle) {
        if start < last {
            continue;
        }
        out.push_str(&haystack[last..start]);
        out.push_str(with);
        last = start + needle.len();
    }
    out.push_str(&haystack[last..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replaces_ids_in_text_and_json() {
        let mut r = Redactor::new();
        r.add("0123abcd-0000-4000-8000-00000000aaaa", "<workspace-id>");
        r.add("short", "<never>");
        let text = "POST https://x/groups/0123ABCD-0000-4000-8000-00000000AAAA/datasets: 400";
        assert_eq!(
            r.text(text),
            "POST https://x/groups/<workspace-id>/datasets: 400"
        );
        assert_eq!(r.text("a short word"), "a short word");
        let mut value = serde_json::json!({"a": ["0123abcd-0000-4000-8000-00000000aaaa"], "n": 1});
        r.value(&mut value);
        assert_eq!(value, serde_json::json!({"a": ["<workspace-id>"], "n": 1}));
    }

    #[test]
    fn longer_ids_win() {
        let mut r = Redactor::new();
        r.add("abcdefgh", "<a>");
        r.add("abcdefgh-ijkl", "<b>");
        assert_eq!(r.text("x abcdefgh-ijkl y abcdefgh"), "x <b> y <a>");
    }

    #[test]
    fn errors_keep_their_variant() {
        let mut r = Redactor::new();
        r.add("0123abcd-0000-4000-8000-00000000aaaa", "<workspace-id>");
        let error = r.error(Error::Transport {
            method: "GET".to_owned(),
            url: "https://x/v1/workspaces/0123abcd-0000-4000-8000-00000000aaaa/items".to_owned(),
            message: "timed out".to_owned(),
        });
        assert_eq!(
            error.to_string(),
            "GET https://x/v1/workspaces/<workspace-id>/items: timed out"
        );
    }
}
