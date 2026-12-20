//! `rayfin-migrate licences`: the third-party data the tool bundles, its licences and the credits
//! they ask for, read from the licence files beside the data (`crates/geo/data/LICENSE-*.md`).

use serde::Serialize;

/// Arguments of `licences`.
#[derive(Debug, clap::Args)]
pub struct Args {
    /// Print each licence file whole as well (`notice`).
    #[arg(long)]
    pub full: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    #[serde(flatten)]
    credit: rfm_geo::credits::DataCredit,
    #[serde(skip_serializing_if = "Option::is_none")]
    notice: Option<&'static str>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Output {
    data: Vec<Entry>,
}

/// Prints `{"data": [...]}`, one entry per bundled data source, the one that requires a credit
/// first.
pub fn run(args: &Args) -> anyhow::Result<()> {
    let data = rfm_geo::credits::data_credits()
        .into_iter()
        .map(|credit| Entry {
            notice: args.full.then_some(credit.notice),
            credit,
        })
        .collect();
    crate::print_json(&Output { data })
}
