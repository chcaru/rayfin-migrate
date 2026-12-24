use serde::{Deserialize, de::DeserializeOwned};
use serde_json::value::RawValue;

use super::{PowerBiClient, RefreshEntry, utc};
use crate::{
    Audience,
    attestation::{
        Cause, Guid, ItemKind, RevisionMismatch, Target, evidence, ready_decode, ready_now,
        ready_read,
    },
    http::{Method, ReadSession},
};

fn object<T: DeserializeOwned>(raw: &RawValue) -> Result<T, RevisionMismatch> {
    let bad = RevisionMismatch::new(Cause::InvalidReply);
    if !raw.get().trim_start().starts_with('{') {
        return Err(bad);
    }
    serde_json::from_str(raw.get()).map_err(|_| bad)
}

impl PowerBiClient {
    /// Reads the named report facts through the comparison session.
    ///
    /// # Errors
    /// The report ID, actual link or PBIR format could not be established.
    pub fn readiness_report(
        &self,
        session: &ReadSession,
        target: &Target,
    ) -> Result<(), RevisionMismatch> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Report {
            id: String,
            dataset_id: String,
            format: String,
        }
        RevisionMismatch::during("report metadata", || {
            let id = target.item(ItemKind::Report);
            let report: Report =
                self.ready_get(session, target, &format!("reports/{}", id.as_str()))?;
            evidence(
                &Guid::parse(&report.id)? == id
                    && &Guid::parse(&report.dataset_id)? == target.item(ItemKind::SemanticModel)
                    && report.format == "PBIR",
            )
        })
    }

    /// Reads the named dataset facts through the comparison session.
    ///
    /// # Errors
    /// The ID, zero replicas and both false identity flags could not be established.
    pub fn readiness_dataset(
        &self,
        session: &ReadSession,
        target: &Target,
    ) -> Result<(), RevisionMismatch> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Dataset {
            id: String,
            query_scale_out_settings: Box<RawValue>,
            is_effective_identity_required: bool,
            is_effective_identity_roles_required: bool,
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Replicas {
            max_read_only_replicas: i32,
        }
        RevisionMismatch::during("dataset metadata", || {
            let id = target.item(ItemKind::SemanticModel);
            let dataset: Dataset =
                self.ready_get(session, target, &format!("datasets/{}", id.as_str()))?;
            let replicas: Replicas = object(&dataset.query_scale_out_settings)?;
            ready_now(session)?;
            evidence(
                &Guid::parse(&dataset.id)? == id
                    && replicas.max_read_only_replicas == 0
                    && !dataset.is_effective_identity_required
                    && !dataset.is_effective_identity_roles_required,
            )
        })
    }

    /// Reads the default refresh history through the comparison session; does not select an epoch.
    ///
    /// # Errors
    /// The history is unreadable, late, empty or contains an unusable entry.
    pub fn readiness_history(
        &self,
        session: &ReadSession,
        target: &Target,
    ) -> Result<Vec<RefreshEntry>, RevisionMismatch> {
        #[derive(Deserialize)]
        struct History {
            value: Vec<Box<RawValue>>,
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
                self.ready_get(session, target, &format!("datasets/{model}/refreshes"))?;
            evidence(!history.value.is_empty())?;
            let entries = history
                .value
                .into_iter()
                .map(|raw| {
                    let entry: Entry = object(&raw)?;
                    let start = utc(&entry.start_time)?;
                    let end = entry
                        .end_time
                        .as_deref()
                        .filter(|s| !s.is_empty())
                        .map(utc)
                        .transpose()?;
                    let finished =
                        matches!(entry.status.as_str(), "Completed" | "Failed" | "Disabled");
                    evidence(
                        !entry.status.trim().is_empty()
                            && (!finished || end.is_some())
                            && end.is_none_or(|end| end >= start),
                    )?;
                    Ok(RefreshEntry {
                        request_id: Guid::parse(&entry.request_id)?,
                        status: entry.status,
                        start,
                        end,
                    })
                })
                .collect::<Result<_, _>>()?;
            ready_now(session)?;
            Ok(entries)
        })
    }

    fn ready_get<T: DeserializeOwned>(
        &self,
        session: &ReadSession,
        target: &Target,
        path: &str,
    ) -> Result<T, RevisionMismatch> {
        let url = format!(
            "{}/groups/{}/{path}",
            self.base,
            target.workspace().as_str()
        );
        let reply = ready_read(session, Method::Get, Audience::PowerBi, url)?;
        ready_decode(session, &reply)
    }
}
