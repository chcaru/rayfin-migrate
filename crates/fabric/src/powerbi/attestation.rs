use std::time::Instant;

use jiff::Timestamp;
use serde::Deserialize;
use serde::de::DeserializeOwned;

use super::PowerBiClient;
use crate::Audience;
use crate::attestation::{
    Cause, Guid, ItemKind, RevisionMismatch, Target, before_deadline, decode, evidence, request,
};

mod readiness;

/// An identified refresh history entry. Selection of the epoch belongs to the caller.
pub struct RefreshEntry {
    /// Checked ID issued for the refresh.
    pub request_id: Guid,
    /// Reported status; an unrecognized status is not proof of completion.
    pub status: String,
    /// Reported UTC start.
    pub start: Timestamp,
    /// Reported UTC end, if present; required for a documented finished status.
    pub end: Option<Timestamp>,
}

impl PowerBiClient {
    pub(crate) fn send_checked_arrow(
        &self,
        workspace: &str,
        model: &str,
        text: &str,
        deadline: Instant,
        check: impl FnOnce(&crate::http::Request) -> bool,
    ) -> Result<Result<crate::http::Response, crate::Error>, RevisionMismatch> {
        use crate::http::{Method, Request};
        let url = self.dataset_url(workspace, model, "executeDaxQueries");
        let request = Request::new(Method::Post, url, Audience::PowerBi)
            .json(&serde_json::json!({ "query": text }))
            .map_err(|_| RevisionMismatch::new(Cause::Evidence))?
            .header("Accept", "application/vnd.apache.arrow.stream")
            .bounded(deadline, crate::arrow::BODY as u64);
        let request = match &self.dax_quota {
            Some(quota) => request.quota(quota.clone()),
            None => request,
        };
        evidence(check(&request))?;
        Ok(self.http.without_retries().send_any_status(&request))
    }

    /// Checks the PBIR report identity and its explicit model binding.
    ///
    /// # Errors
    /// The reply is unavailable, expired, malformed, not PBIR, or bound elsewhere.
    pub fn check_report(&self, target: &Target, deadline: Instant) -> Result<(), RevisionMismatch> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Report {
            id: String,
            dataset_id: String,
            format: String,
        }
        RevisionMismatch::during("report metadata", || {
            let report = target.item(ItemKind::Report);
            let value: Report =
                self.attestation_get(target, &format!("reports/{}", report.as_str()), deadline)?;
            evidence(
                &Guid::parse(&value.id)? == report
                    && &Guid::parse(&value.dataset_id)? == target.item(ItemKind::SemanticModel)
                    && value.format == "PBIR",
            )
        })
    }

    /// Checks the dataset ID, explicit absence of replicas and both identity flags.
    ///
    /// # Errors
    /// The reply is unavailable, expired, malformed, or lacks any of the required facts.
    pub fn check_dataset(
        &self,
        target: &Target,
        deadline: Instant,
    ) -> Result<(), RevisionMismatch> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Dataset {
            id: String,
            query_scale_out_settings: Replicas,
            is_effective_identity_required: bool,
            is_effective_identity_roles_required: bool,
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Replicas {
            max_read_only_replicas: i32,
        }
        RevisionMismatch::during("dataset metadata", || {
            let model = target.item(ItemKind::SemanticModel);
            let value: Dataset =
                self.attestation_get(target, &format!("datasets/{}", model.as_str()), deadline)?;
            evidence(
                &Guid::parse(&value.id)? == model
                    && value.query_scale_out_settings.max_read_only_replicas == 0
                    && !value.is_effective_identity_required
                    && !value.is_effective_identity_roles_required,
            )
        })
    }

    /// Uses the documented default (the last available 60 entries), without assuming reply order.
    /// A `Cancelled` entry without an end time is retained; this read does not select an epoch.
    ///
    /// # Errors
    /// The history is unavailable, expired, empty, or contains an unusable entry.
    pub fn refresh_history(
        &self,
        target: &Target,
        deadline: Instant,
    ) -> Result<Vec<RefreshEntry>, RevisionMismatch> {
        #[derive(Deserialize)]
        struct History {
            value: Vec<Entry>,
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Entry {
            request_id: String,
            status: String,
            start_time: String,
            end_time: Option<String>,
        }
        RevisionMismatch::during("refresh history", || {
            let model = target.item(ItemKind::SemanticModel).as_str();
            let history: History =
                self.attestation_get(target, &format!("datasets/{model}/refreshes"), deadline)?;
            evidence(!history.value.is_empty())?;
            let entries = history
                .value
                .into_iter()
                .map(|entry| {
                    let request_id = Guid::parse(&entry.request_id)?;
                    let start = utc(&entry.start_time)?;
                    let end = entry
                        .end_time
                        .as_deref()
                        .filter(|s| !s.is_empty())
                        .map(utc)
                        .transpose()?;
                    let finished =
                        matches!(entry.status.as_str(), "Completed" | "Failed" | "Disabled");
                    evidence(!entry.status.trim().is_empty() && (!finished || end.is_some()))?;
                    evidence(end.is_none_or(|end| end >= start))?;
                    Ok(RefreshEntry {
                        request_id,
                        status: entry.status,
                        start,
                        end,
                    })
                })
                .collect::<Result<_, _>>()?;
            before_deadline(&self.http, deadline)?;
            Ok(entries)
        })
    }

    fn attestation_get<T: DeserializeOwned>(
        &self,
        target: &Target,
        path: &str,
        deadline: Instant,
    ) -> Result<T, RevisionMismatch> {
        let url = format!(
            "{}/groups/{}/{path}",
            self.base,
            target.workspace().as_str()
        );
        let response = request(&self.http, Audience::PowerBi, url, deadline)?;
        decode(&self.http, &response, deadline)
    }
}

fn utc(text: &str) -> Result<Timestamp, RevisionMismatch> {
    evidence(text.ends_with('Z') || text.ends_with("+00:00"))?;
    text.parse()
        .map_err(|_| RevisionMismatch::new(Cause::Evidence))
}
