use std::time::Instant;

mod definitions;
mod readiness;

use super::{FabricClient, Item};
use crate::Audience;
use crate::attestation::{
    Cause, Guid, ItemKind, RevisionMismatch, Target, decode, evidence, request,
};

impl FabricClient {
    /// Checks that the two attestation clients share their token provider and clock.
    #[must_use]
    pub fn shares_attestation_context(&self, pbi: &crate::PowerBiClient) -> bool {
        self.http.shares_read_context(pbi.http())
    }

    /// Checks an item's explicit workspace, ID and kind under the caller's deadline.
    ///
    /// # Errors
    /// The reply is unavailable, expired, malformed or does not establish all three facts.
    pub fn check_item(
        &self,
        target: &Target,
        kind: ItemKind,
        deadline: Instant,
    ) -> Result<(), RevisionMismatch> {
        let read = match kind {
            ItemKind::Report => "Fabric report item",
            ItemKind::SemanticModel => "Fabric semantic model item",
        };
        RevisionMismatch::during(read, || {
            let workspace = target.workspace();
            let id = target.item(kind);
            let url = self.workspace_url(workspace.as_str(), &format!("items/{}", id.as_str()));
            let response = request(&self.http, Audience::Fabric, url, deadline)?;
            let item: Item = decode(&self.http, &response, deadline)?;
            let workspace_id = item
                .workspace_id
                .as_deref()
                .ok_or(RevisionMismatch::new(Cause::Evidence))?;
            evidence(
                &Guid::parse(workspace_id)? == workspace
                    && &Guid::parse(&item.id)? == id
                    && item.item_type == kind.item_type(),
            )
        })
    }
}
