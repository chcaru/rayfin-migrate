//! Live tests of the semantic model and DAX clients against a real Fabric workspace. Ignored by
//! default; see `docs/spikes/model-and-dax.md`.
//!
//! They need a staging run in the lakehouse (`rayfin-migrate fabric stage`). Run, in PowerShell:
//!
//! ```text
//! $env:RFM_FABRIC_WORKSPACE_ID = "<workspace-id>"
//! cargo test -p rfm-fabric --test model -- --ignored --nocapture --test-threads 1
//! ```
//!
//! `RFM_MODEL_STAGING_ID` picks the staging run (default `seattle`) and `RFM_MODEL_PAUSE_SECS`
//! the idle time before the "after a pause" query (default 300; 0 skips it). Models are named
//! `rfm_spike_model_<staging-id>` and left in place. The measurements are printed as JSON on
//! stderr; they hold no ids and no column names.

#![allow(clippy::unwrap_used, clippy::expect_used, reason = "live test helpers")]

use std::sync::Arc;
use std::time::{Duration, Instant};

use rfm_fabric::dax::{DaxQuery, DaxTransport as _, DaxType, DaxValue, ExecuteQueriesTransport};
use rfm_fabric::g0::StagingResult;
use rfm_fabric::model::{self, FromStagingOptions};
use rfm_fabric::stage;
use rfm_fabric::{
    AzureCliTokenProvider, EnvTokenProvider, FabricClient, HttpClient, OneLakeClient,
    PowerBiClient, TokenProvider,
};
use serde_json::json;

struct Live {
    workspace_id: String,
    fabric: FabricClient,
    onelake: OneLakeClient,
    powerbi: PowerBiClient,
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
        onelake: OneLakeClient::new(http.clone(), &workspace_id),
        powerbi: PowerBiClient::new(http),
        workspace_id,
    })
}

fn ms(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap()
}

fn timed(transport: &ExecuteQueriesTransport, query: &DaxQuery) -> u64 {
    let started = Instant::now();
    transport.execute(query).unwrap();
    ms(started)
}

fn summary(mut samples: Vec<u64>) -> serde_json::Value {
    samples.sort_unstable();
    let median = samples[samples.len() / 2];
    json!({
        "n": samples.len(),
        "medianMs": median,
        "minMs": samples[0],
        "maxMs": samples[samples.len() - 1],
    })
}

fn staging_id() -> String {
    std::env::var("RFM_MODEL_STAGING_ID").unwrap_or_else(|_| "seattle".to_owned())
}

fn read_staging(live: &Live, staging_id: &str) -> StagingResult {
    let lakehouse = live
        .fabric
        .find_item(&live.workspace_id, "Lakehouse", stage::DEFAULT_LAKEHOUSE)
        .unwrap()
        .expect("the staging lakehouse");
    let path = format!("Files/rfm/staging/{staging_id}/g0.json");
    let bytes = live.onelake.read(&lakehouse.id, &path).unwrap().unwrap();
    serde_json::from_slice(&bytes).unwrap()
}

/// Builds the model from a staging run (an update when it exists), then measures a second
/// reframe, the first query after it, the warm floor, a grouped aggregate over the largest
/// table, 8 queries in sequence and in parallel, and a query after an idle pause.
#[test]
#[ignore = "needs a Fabric workspace (RFM_FABRIC_WORKSPACE_ID), a staging run and a token"]
fn model_from_staging_and_query_latency() {
    let Some(live) = live() else { return };
    let staging_id = staging_id();
    let name = format!("{}{staging_id}", model::MODEL_PREFIX);
    let out = tempfile::tempdir().unwrap();
    let options = FromStagingOptions::new(
        live.workspace_id.clone(),
        staging_id.clone(),
        name.clone(),
        out.path().to_path_buf(),
    );
    let report = model::from_staging(
        &live.fabric,
        &live.onelake,
        &live.powerbi,
        &options,
        &mut |line| eprintln!("{line}"),
    )
    .unwrap();
    assert!(report.passed, "{report:#?}");

    let item = live
        .fabric
        .find_item(&live.workspace_id, model::SEMANTIC_MODEL, &name)
        .unwrap()
        .unwrap();
    let transport =
        ExecuteQueriesTransport::new(live.powerbi.clone(), &live.workspace_id, &item.id);

    let started = Instant::now();
    let reframe = live.powerbi.refresh(&live.workspace_id, &item.id).unwrap();
    let reframe_ms = ms(started);
    let trivial = DaxQuery::new("EVALUATE ROW(\"x\", 1)").expect("[x]", DaxType::Int64);
    let first_after_reframe = timed(&transport, &trivial);
    let floor: Vec<u64> = (0..20).map(|_| timed(&transport, &trivial)).collect();

    // The largest table, one text column to group by and one numeric column to sum, chosen at
    // run time so that no column name of the sample is written down.
    let staging = read_staging(&live, &staging_id);
    let largest = staging
        .tables
        .iter()
        .filter(|t| t.status == "succeeded")
        .max_by_key(|t| t.extract_stats.as_ref().map_or(0, |s| s.row_count))
        .unwrap();
    let table = rfm_fabric::dax::table_ref(largest.delta_table.as_deref().unwrap());
    let column_of = |types: &[&str]| {
        largest
            .columns
            .iter()
            .find(|c| c.delta_type.as_deref().is_some_and(|t| types.contains(&t)))
            .and_then(|c| c.delta_name.clone())
            .unwrap()
    };
    let group_by = column_of(&["string"]);
    let measure = column_of(&["double", "long"]);
    let col = |c: &str| format!("{table}[{}]", c.replace(']', "]]"));
    let grouped = DaxQuery::new(format!(
        "EVALUATE SUMMARIZECOLUMNS({}, \"n\", COUNTROWS({table}), \"v\", SUM({}))",
        col(&group_by),
        col(&measure)
    ));
    let mut grouped_rows = 0;
    let grouped_ms: Vec<u64> = (0..3)
        .map(|_| {
            let started = Instant::now();
            grouped_rows = transport.execute(&grouped).unwrap().rows.len();
            ms(started)
        })
        .collect();

    // Eight distinct card-like queries (distinct texts, so no result is reused).
    let cards: Vec<DaxQuery> = (0..8)
        .map(|i| {
            DaxQuery::new(format!(
                "EVALUATE ROW(\"n\", COUNTROWS({table}), \"k\", {i})"
            ))
        })
        .collect();
    let started = Instant::now();
    for query in &cards {
        transport.execute(query).unwrap();
    }
    let sequential_ms = ms(started);
    let started = Instant::now();
    std::thread::scope(|scope| {
        let handles: Vec<_> = cards
            .iter()
            .map(|query| {
                let transport = transport.clone();
                scope.spawn(move || transport.execute(query).map(|r| r.rows.len()))
            })
            .collect();
        for handle in handles {
            assert_eq!(handle.join().unwrap().unwrap(), 1);
        }
    });
    let parallel_ms = ms(started);

    let pause_secs: u64 = std::env::var("RFM_MODEL_PAUSE_SECS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(300);
    let after_pause = (pause_secs > 0).then(|| {
        std::thread::sleep(Duration::from_secs(pause_secs));
        let started = Instant::now();
        let result = transport.execute(&cards[0]).unwrap();
        assert!(matches!(result.rows[0][0], DaxValue::Int64(_)));
        ms(started)
    });

    let measurements = json!({
        "stagingId": staging_id,
        "created": report.created,
        "deployTimings": report.timings,
        "refreshInDeploy": report.refresh,
        "reframe": { "clientMs": reframe_ms, "serviceMs": reframe.service_ms, "polls": reframe.polls },
        "firstQueryAfterReframeMs": first_after_reframe,
        "floor": summary(floor),
        "grouped": { "rows": grouped_rows, "runsMs": grouped_ms },
        "eightCards": { "sequentialMs": sequential_ms, "parallelMs": parallel_ms },
        "pause": { "secs": pause_secs, "queryMs": after_pause },
    });
    eprintln!("{}", serde_json::to_string_pretty(&measurements).unwrap());
}

/// Runs the type probe of the spike record: one row with a value of every DAX type, the blank
/// and the non-finite doubles, and checks how each comes back.
#[test]
#[ignore = "needs a Fabric workspace (RFM_FABRIC_WORKSPACE_ID), a staging run and a token"]
fn every_dax_type_comes_back_typed() {
    let Some(live) = live() else { return };
    let name = format!("{}{}", model::MODEL_PREFIX, staging_id());
    let Some(item) = live
        .fabric
        .find_item(&live.workspace_id, model::SEMANTIC_MODEL, &name)
        .unwrap()
    else {
        eprintln!("there is no model {name}; run the other live test first");
        return;
    };
    let transport =
        ExecuteQueriesTransport::new(live.powerbi.clone(), &live.workspace_id, &item.id);
    // A column of only non-finite doubles is inferred as text, and currency as a double, so
    // those three are declared.
    let probe = DaxQuery::new(TYPE_PROBE)
        .expect("[currency]", DaxType::Decimal)
        .expect("[inf]", DaxType::Double)
        .expect("[nan]", DaxType::Double);
    let result = transport.execute(&probe).unwrap();
    let types: Vec<(&str, DaxType)> = result
        .columns
        .iter()
        .map(|c| (c.name.as_str(), c.data_type))
        .collect();
    eprintln!("{}", serde_json::to_string_pretty(&result).unwrap());
    assert_eq!(
        types,
        [
            ("[int]", DaxType::Int64),
            ("[bigInt]", DaxType::Int64),
            ("[double]", DaxType::Double),
            ("[tiny]", DaxType::Double),
            ("[huge]", DaxType::Double),
            ("[currency]", DaxType::Decimal),
            ("[dateTime]", DaxType::DateTime),
            ("[date]", DaxType::DateTime),
            ("[bool]", DaxType::Boolean),
            ("[text]", DaxType::String),
            ("[emptyText]", DaxType::String),
            ("[blank]", DaxType::Unknown),
            ("[zero]", DaxType::Int64),
            ("[inf]", DaxType::Double),
            ("[nan]", DaxType::Double),
        ]
    );
    let row = &result.rows[0];
    assert_eq!(row[1], DaxValue::Int64(9_223_372_036_854_775_807));
    assert_eq!(row[2], DaxValue::Double(0.1 + 0.2));
    assert_eq!(row[5], DaxValue::Decimal("12.3456".to_owned()));
    assert_eq!(row[10], DaxValue::String(String::new()));
    assert_eq!(row[11], DaxValue::Blank);
    assert_eq!(row[12], DaxValue::Int64(0));
    assert_eq!(row[13], DaxValue::Double(f64::INFINITY));
    assert!(matches!(row[14], DaxValue::Double(v) if v.is_nan()));
}

/// One row with a value of every type `executeQueries` can return.
const TYPE_PROBE: &str = r#"EVALUATE ROW(
    "int", 42,
    "bigInt", 9223372036854775807,
    "double", 0.1 + 0.2,
    "tiny", 1E-300,
    "huge", 1.7976931348623157E+308,
    "currency", CURRENCY(12.3456),
    "dateTime", DATE(2024, 2, 29) + TIME(13, 45, 30),
    "date", DATE(1900, 1, 1),
    "bool", TRUE(),
    "text", "a ""quoted"" ünïcode text",
    "emptyText", "",
    "blank", BLANK(),
    "zero", 0,
    "inf", 1/0,
    "nan", 0/0
)"#;
