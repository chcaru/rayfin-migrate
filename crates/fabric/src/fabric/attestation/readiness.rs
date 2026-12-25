use std::time::{Duration, Instant};

use serde::Deserialize;

use super::{
    FabricClient, Item,
    definitions::{definition_shape, header, operation_at, retry_delay},
};
use crate::{
    Audience, ItemDefinition, PowerBiClient,
    attestation::{
        Cause, Guid, ItemKind, RevisionMismatch, Target, evidence, ready_decode, ready_follow,
        ready_now, ready_read,
    },
    fabric::OperationState,
    http::{Method, ReadSession, Response},
};

struct DefinitionRead {
    kind: ItemKind,
    reply: Response,
    pending: Option<(Guid, Instant)>,
}

fn retry_at(
    session: &ReadSession,
    reply: &Response,
    interval: Duration,
) -> Result<Instant, RevisionMismatch> {
    let clock = session.clock();
    let delay = match header(reply, "retry-after")? {
        None => interval,
        Some(value) => retry_delay(value, clock.wall())?.max(Duration::from_secs(1)),
    };
    clock
        .now()
        .checked_add(delay)
        .filter(|at| *at < session.deadline())
        .ok_or_else(|| RevisionMismatch::new(Cause::Deadline))
}

impl FabricClient {
    /// Checks the named workspace, ID and kind of a Fabric item through the comparison session.
    ///
    /// # Errors
    /// The read failed or did not prove the selected item.
    pub fn readiness_item(
        &self,
        session: &ReadSession,
        target: &Target,
        kind: ItemKind,
    ) -> Result<(), RevisionMismatch> {
        self.ready_item(session, target, kind).map(|_| ())
    }

    fn ready_item(
        &self,
        session: &ReadSession,
        target: &Target,
        kind: ItemKind,
    ) -> Result<Item, RevisionMismatch> {
        let label = match kind {
            ItemKind::Report => "Fabric report item",
            ItemKind::SemanticModel => "Fabric semantic model item",
        };
        RevisionMismatch::during(label, || {
            let (workspace, id) = (target.workspace(), target.item(kind));
            let url = self.workspace_url(workspace.as_str(), &format!("items/{}", id.as_str()));
            let reply = ready_read(session, Method::Get, Audience::Fabric, url)?;
            let item: Item = ready_decode(session, &reply)?;
            evidence(
                &Guid::parse(item.workspace_id.as_deref().unwrap_or_default())? == workspace
                    && &Guid::parse(&item.id)? == id
                    && item.item_type == kind.item_type(),
            )?;
            Ok(item)
        })
    }

    /// Reads both checked definitions and their independently scoped workspace and catalog names.
    /// Any follow-ups use the checked operation ID on the configured base, not its `Location`.
    ///
    /// # Errors
    /// A required fact or read is incomplete, ambiguous or late, or the matcher rejects the pair.
    pub fn readiness_definition_pair<T>(
        &self,
        pbi: &PowerBiClient,
        session: &ReadSession,
        target: &Target,
        compare: impl FnOnce(ItemDefinition, ItemDefinition, &str, &str) -> Result<T, RevisionMismatch>,
    ) -> Result<T, RevisionMismatch> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Workspace {
            id: String,
            display_name: String,
        }
        let workspace = RevisionMismatch::during("definition workspace", || {
            let id = target.workspace();
            let url = self.url(&format!("workspaces/{}", id.as_str()));
            let reply = ready_read(session, Method::Get, Audience::Fabric, url)?;
            let workspace: Workspace = ready_decode(session, &reply)?;
            evidence(
                &Guid::parse(&workspace.id)? == id && !workspace.display_name.trim().is_empty(),
            )?;
            Ok(workspace.display_name)
        })?;
        self.readiness_item(session, target, ItemKind::Report)?;
        let model = self.ready_item(session, target, ItemKind::SemanticModel)?;
        evidence(!model.display_name.trim().is_empty())?;
        pbi.readiness_report(session, target)?;
        let mut reads = [
            self.start_definition(session, target, ItemKind::Report)?,
            self.start_definition(session, target, ItemKind::SemanticModel)?,
        ];
        evidence(!matches!((&reads[0].pending, &reads[1].pending),
            (Some((a, _)), Some((b, _))) if a == b))?;
        self.finish_definitions(session, &mut reads)?;
        let [report, data] = reads;
        let matched = compare(
            decode_definition(session, report)?,
            decode_definition(session, data)?,
            &workspace,
            &model.display_name,
        )?;
        evidence(session.counts().definitions_settled())?;
        ready_now(session)?;
        Ok(matched)
    }

    fn start_definition(
        &self,
        session: &ReadSession,
        target: &Target,
        kind: ItemKind,
    ) -> Result<DefinitionRead, RevisionMismatch> {
        let (format, post, operation, _) = definition_labels(kind);
        let route = format!(
            "items/{}/getDefinition?format={format}",
            target.item(kind).as_str()
        );
        let url = self.workspace_url(target.workspace().as_str(), &route);
        let reply = RevisionMismatch::during(post, || {
            let reply = ready_read(session, Method::Post, Audience::Fabric, url)?;
            if !matches!(reply.status, 200 | 202) {
                return Err(RevisionMismatch::new(Cause::Status(reply.status)));
            }
            Ok(reply)
        })?;
        let mut pending = None;
        if reply.status == 202 {
            RevisionMismatch::during(operation, || {
                let id = operation_at(&self.base, &reply, None, false)?;
                pending = Some((id, retry_at(session, &reply, self.poll.interval)?));
                Ok(())
            })?;
        }
        Ok(DefinitionRead {
            kind,
            reply,
            pending,
        })
    }

    fn finish_definitions(
        &self,
        session: &ReadSession,
        reads: &mut [DefinitionRead],
    ) -> Result<(), RevisionMismatch> {
        let pending_at = |r: &DefinitionRead| Some(r.pending.as_ref()?.1);
        while let Some(at) = reads.iter().filter_map(pending_at).max() {
            if !session.can_follow() {
                return Err(RevisionMismatch::new(Cause::Transport));
            }
            // Both operations must be eligible before a round begins.
            let delay = at.saturating_duration_since(session.clock().now());
            if !delay.is_zero() {
                session.clock().sleep(delay);
            }
            for read in &mut *reads {
                if let Some((id, _)) = read.pending.take() {
                    RevisionMismatch::during(definition_labels(read.kind).2, || {
                        let url = self.url(&format!("operations/{}", id.as_str()));
                        let reply = ready_follow(session, url.clone())?;
                        let state: OperationState = ready_decode(session, &reply)?;
                        let succeeded = state.status == "Succeeded";
                        let failed = state.status == "Failed";
                        evidence(
                            succeeded
                                || failed
                                || matches!(state.status.as_str(), "Running" | "NotStarted"),
                        )?;
                        operation_at(&self.base, &reply, Some(&id), succeeded)?;
                        if succeeded || failed {
                            ready_now(session)?;
                            session.finished_definition();
                        }
                        evidence(!failed)?;
                        if succeeded {
                            read.reply = ready_follow(session, format!("{url}/result"))?;
                        } else {
                            read.pending =
                                Some((id, retry_at(session, &reply, self.poll.interval)?));
                        }
                        Ok(())
                    })?;
                }
            }
        }
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn readiness_definition(
        &self,
        session: &ReadSession,
        target: &Target,
        kind: ItemKind,
    ) -> Result<ItemDefinition, RevisionMismatch> {
        let mut read = self.start_definition(session, target, kind)?;
        self.finish_definitions(session, std::slice::from_mut(&mut read))?;
        decode_definition(session, read)
    }
}

#[rustfmt::skip]
fn definition_labels(kind: ItemKind) -> (&'static str, &'static str, &'static str, &'static str) {
    match kind {
        ItemKind::Report => ("PBIR", "report definition POST", "report definition operation", "report definition envelope"),
        ItemKind::SemanticModel => ("TMDL", "model definition POST", "model definition operation", "model definition envelope"),
    }
}

fn decode_definition(
    session: &ReadSession,
    read: DefinitionRead,
) -> Result<ItemDefinition, RevisionMismatch> {
    let DefinitionRead { kind, reply, .. } = read;
    let (format, _, _, envelope) = definition_labels(kind);
    RevisionMismatch::during(envelope, || {
        #[derive(Deserialize)]
        struct Envelope {
            definition: ItemDefinition,
        }
        let Envelope { definition } = ready_decode(session, &reply)?;
        let shape: serde_json::Value = ready_decode(session, &reply)?;
        evidence(
            shape
                .pointer("/definition/parts")
                .and_then(serde_json::Value::as_array)
                .is_some_and(|p| p.iter().all(serde_json::Value::is_object))
                && shape
                    .pointer("/definition/format")
                    .is_none_or(|f| f.as_str() == Some(format))
                && definition_shape(&definition, kind),
        )?;
        ready_now(session)?;
        Ok(definition)
    })
}
