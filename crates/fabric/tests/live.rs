//! Live tests against a real Fabric workspace. Ignored by default; see `docs/spikes/staging.md`.
//!
//! Run with the corpus fetched and, in PowerShell:
//!
//! ```text
//! $env:RFM_FABRIC_WORKSPACE_ID = "<workspace-id>"
//! cargo test -p rfm-fabric --test live -- --ignored --nocapture --test-threads 1
//! ```
//!
//! Tokens come from RFM_FABRIC_TOKEN and RFM_ONELAKE_TOKEN when RFM_FABRIC_TOKEN is set, otherwise
//! from the signed-in Azure CLI. Items are created with the `rfm_spike_` prefix and left in place.

#![allow(clippy::unwrap_used, clippy::expect_used, reason = "live test helpers")]

use std::sync::Arc;

use rfm_fabric::g0::{Outcome, Parity};
use rfm_fabric::stage::{self, StageOptions};
use rfm_fabric::{
    AzureCliTokenProvider, EnvTokenProvider, FabricClient, HttpClient, OneLakeClient, TokenProvider,
};

struct Live {
    workspace_id: String,
    fabric: FabricClient,
    onelake: OneLakeClient,
}

fn live() -> Option<Live> {
    let Some(workspace_id) = std::env::var("RFM_FABRIC_WORKSPACE_ID")
        .ok()
        .filter(|v| !v.trim().is_empty())
    else {
        eprintln!("RFM_FABRIC_WORKSPACE_ID is not set; skipping the live test");
        return None;
    };
    let env = EnvTokenProvider::new();
    let tokens: Arc<dyn TokenProvider> = if env.is_configured() {
        Arc::new(env)
    } else {
        Arc::new(AzureCliTokenProvider::new().expect("the Azure CLI is needed for tokens"))
    };
    let http = HttpClient::new(tokens);
    Some(Live {
        fabric: FabricClient::new(http.clone()),
        onelake: OneLakeClient::new(http, &workspace_id),
        workspace_id,
    })
}

#[test]
#[ignore = "needs a Fabric workspace (RFM_FABRIC_WORKSPACE_ID) and a token"]
fn onelake_files_round_trip() {
    let Some(live) = live() else { return };
    let (lakehouse, _) = live
        .fabric
        .ensure_lakehouse(&live.workspace_id, stage::DEFAULT_LAKEHOUSE, None)
        .unwrap();
    let onelake = live.onelake.clone().with_chunk_size(3);
    let path = "Files/rfm/live-test/round-trip.bin";
    let data: Vec<u8> = (0..=255).collect();
    assert_eq!(
        onelake.upload_bytes(&lakehouse.id, path, &data).unwrap(),
        256
    );
    assert_eq!(onelake.read(&lakehouse.id, path).unwrap().unwrap(), data);
    let listed = onelake
        .list(&lakehouse.id, "Files/rfm/live-test", false)
        .unwrap()
        .unwrap();
    assert!(
        listed
            .iter()
            .any(|e| e.name.ends_with("round-trip.bin") && e.content_length == 256)
    );
    assert!(onelake.delete(&lakehouse.id, path, false).unwrap());
    assert!(onelake.read(&lakehouse.id, path).unwrap().is_none());
}

#[test]
#[ignore = "needs a Fabric workspace (RFM_FABRIC_WORKSPACE_ID), a token and the corpus"]
fn stages_the_lod_extract_and_passes_g0() {
    let Some(live) = live() else { return };
    let Some(workbook) = rfm_testkit::corpus::workbook("lod") else {
        return;
    };
    let mut options = StageOptions::new(live.workspace_id.clone());
    options.staging_id = Some("live_lod".to_owned());
    let report = stage::stage(
        &live.fabric,
        &live.onelake,
        &workbook,
        &options,
        &mut |line| {
            eprintln!("{line}");
        },
    )
    .unwrap();
    assert_eq!(report.outcome, Outcome::Pass, "{report:#?}");
    assert_eq!(report.job.status, "Completed");
    let verdict = report.verdict.as_ref().unwrap();
    assert!(!verdict.tables.is_empty());
    for table in &verdict.tables {
        let delta = table.delta_table.as_deref().unwrap();
        assert!(delta.starts_with("live_lod_"), "{delta}");
        // Listed, or named as not yet listed: the tables API can follow OneLake by minutes.
        assert!(
            report.lakehouse_tables.iter().any(|t| t == delta)
                || verdict.not_yet_listed.iter().any(|t| t == delta)
        );
        assert!(table.rows.is_some());
        assert!(table.checks_compared > 2);
        assert!(table.columns.iter().all(|c| c.parity == Parity::Match));
    }
    assert!(report.notebook_timings.contains_key("total"));
}
