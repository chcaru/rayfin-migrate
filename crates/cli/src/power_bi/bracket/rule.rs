use crate::power_bi::report::OFFLINE_RULES;

macro_rules! inputs {
    ($($path:literal),+ $(,)?) => {
        &[$(($path, include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../", $path)).as_slice())),+]
    };
}

const LIVE: &[(&str, &[u8])] = inputs![
    "crates/cli/src/power_bi.rs",
    "crates/cli/src/power_bi/bounded.rs",
    "crates/cli/src/power_bi/bracket.rs",
    "crates/cli/src/power_bi/bracket/authority.rs",
    "crates/cli/src/power_bi/bracket/diagnostics.rs",
    "crates/cli/src/power_bi/bracket/rule.rs",
    "crates/cli/src/power_bi/report/readiness.rs",
    "crates/cli/src/run.rs",
    "crates/fabric/src/arrow.rs",
    "crates/fabric/src/arrow/bounded.rs",
    "crates/fabric/src/attestation.rs",
    "crates/fabric/src/auth.rs",
    "crates/fabric/src/auth/readiness.rs",
    "crates/fabric/src/auth/readiness/windows.rs",
    "crates/fabric/src/dax.rs",
    "crates/fabric/src/dax_requests.rs",
    "crates/fabric/src/dax_requests/bounded.rs",
    "crates/fabric/src/dax_requests/bounded/readiness.rs",
    "crates/fabric/src/encoding.rs",
    "crates/fabric/src/environment.rs",
    "crates/fabric/src/fabric.rs",
    "crates/fabric/src/fabric/attestation.rs",
    "crates/fabric/src/fabric/attestation/definitions.rs",
    "crates/fabric/src/fabric/attestation/readiness.rs",
    "crates/fabric/src/http.rs",
    "crates/fabric/src/http/readiness.rs",
    "crates/fabric/src/lz4.rs",
    "crates/fabric/src/powerbi.rs",
    "crates/fabric/src/powerbi/attestation.rs",
    "crates/fabric/src/powerbi/attestation/readiness.rs",
    "crates/fabric/src/quota.rs",
    "crates/fabric/src/quota/readiness.rs",
    "crates/powerbi/src/budget.rs",
    "crates/powerbi/src/codes.rs",
    "crates/powerbi/src/comparison.rs",
    "crates/powerbi/src/comparison/count.rs",
    "crates/powerbi/src/dax_token.rs",
    "crates/powerbi/src/decode.rs",
    "crates/powerbi/src/error.rs",
    "crates/powerbi/src/facts.rs",
    "crates/powerbi/src/inventory.rs",
    "crates/powerbi/src/inventory/model.rs",
    "crates/powerbi/src/json.rs",
    "crates/powerbi/src/limits.rs",
    "crates/powerbi/src/model.rs",
    "crates/powerbi/src/model/attested.rs",
    "crates/powerbi/src/model/binding.rs",
    "crates/powerbi/src/model/definition.rs",
    "crates/powerbi/src/model/definition/context.rs",
    "crates/powerbi/src/model/definition/graph.rs",
    "crates/powerbi/src/model/keys.rs",
    "crates/powerbi/src/order.rs",
    "crates/powerbi/src/predicate.rs",
    "crates/powerbi/src/produce/dax.rs",
    "crates/powerbi/src/produce/filters.rs",
    "crates/powerbi/src/produce/grammar.rs",
    "crates/powerbi/src/produce/number_format.rs",
    "crates/powerbi/src/produce/query.rs",
    "crates/powerbi/src/produce/record.rs",
    "crates/powerbi/src/query.rs",
    "crates/powerbi/src/report_json.rs",
    "crates/powerbi/src/revision.rs",
    "crates/powerbi/src/revision/definitions.rs",
    "crates/powerbi/src/slicer.rs",
    "crates/powerbi/src/tmdl.rs",
];

pub(in crate::power_bi) fn manifest() -> Vec<(&'static str, &'static [u8])> {
    [OFFLINE_RULES, LIVE].concat()
}

#[cfg(test)]
pub(in crate::power_bi) fn live_print() -> String {
    rfm_run::rules::report_rules_print(&manifest())
}

#[cfg(test)]
mod tests;
