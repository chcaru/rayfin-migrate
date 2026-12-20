//! The third-party data the tool bundles, and what each licence asks of what is shipped with it
//! (`docs/spikes/maps.md`, "Credits"). The text is read from the licence files beside the data
//! (`crates/geo/data/LICENSE-*.md`), so the command line, the generated map and the files say the
//! same thing.

use serde::Serialize;

use crate::gazetteer::{CITIES_LICENCE, LICENCE, US_CENSUS_LICENCE, US_GNIS_LICENCE};

/// One bundled data source.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DataCredit {
    /// A stable id (`geonames`, `naturalEarth`, `usCensus`, `usgsGnis`).
    pub id: &'static str,
    /// Who publishes it.
    pub name: &'static str,
    /// What the tool takes from it.
    pub holds: &'static str,
    /// The bundled files, relative to the repository.
    pub files: &'static [&'static str],
    /// The licence, as an SPDX id where there is one.
    pub licence: &'static str,
    /// Whether the licence requires the credit wherever the data is shipped.
    pub attribution_required: bool,
    /// The line to show (required), or the acknowledgment the publisher asks for (optional).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub credit: Option<&'static str>,
    /// Where a generated app shows it.
    pub shown: &'static str,
    /// The licence file kept beside the data, whole.
    #[serde(skip)]
    pub notice: &'static str,
}

/// The credit a map that places a city by the GeoNames data shows, as `LICENSE-geonames.md` gives
/// it (the indented line under "Attribution").
#[must_use]
pub fn geonames_credit() -> &'static str {
    indented_after(CITIES_LICENCE, "Attribution").unwrap_or("GeoNames (geonames.org), CC BY 4.0")
}

/// The acknowledgment the USGS asks for, as `LICENSE-usgs-gnis.md` gives it (the paragraph that
/// starts with "Acknowledgment:", without that word).
#[must_use]
pub fn usgs_gnis_acknowledgment() -> &'static str {
    static ACK: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    ACK.get_or_init(|| {
        paragraph_after(US_GNIS_LICENCE, "Acknowledgment: ")
            .unwrap_or_else(|| "U.S. Geological Survey, GNIS".to_owned())
    })
}

/// Every bundled data source, the one whose licence requires a credit first.
#[must_use]
pub fn data_credits() -> Vec<DataCredit> {
    vec![
        DataCredit {
            id: "geonames",
            name: "GeoNames",
            holds: "cities of 15,000 people or more outside the US: names and points",
            files: &["crates/geo/data/cities.tsv"],
            licence: "CC-BY-4.0",
            attribution_required: true,
            credit: Some(geonames_credit()),
            shown: "in the corner of every generated map that places a city by it",
            notice: CITIES_LICENCE,
        },
        DataCredit {
            id: "naturalEarth",
            name: "Natural Earth",
            holds: "countries and first-level regions: names, points and the outlines the apps draw",
            files: &[
                "crates/geo/data/gazetteer.tsv",
                "packages/kit/geo/countries.json",
                "packages/kit/geo/regions/",
            ],
            licence: "public domain",
            attribution_required: false,
            credit: None,
            shown: "nowhere: no credit is needed",
            notice: LICENCE,
        },
        DataCredit {
            id: "usCensus",
            name: "US Census Bureau",
            holds: "US cities and ZIP Code Tabulation Areas: names and points",
            files: &[
                "crates/geo/data/us-places.tsv",
                "crates/geo/data/us-postal.tsv",
            ],
            licence: "public domain",
            attribution_required: false,
            credit: None,
            shown: "nowhere: no credit is needed, and none implies the Bureau's endorsement",
            notice: US_CENSUS_LICENCE,
        },
        DataCredit {
            id: "usgsGnis",
            name: "U.S. Geological Survey, Geographic Names Information System",
            holds: "US populated places the Census files do not hold: names and points",
            files: &["crates/geo/data/us-gnis.tsv.gz"],
            licence: "public domain",
            attribution_required: false,
            credit: Some(usgs_gnis_acknowledgment()),
            shown: "here only: the acknowledgment is appreciated, not required",
            notice: US_GNIS_LICENCE,
        },
    ]
}

/// The first line indented by four spaces after the line that starts with `heading`.
fn indented_after(text: &'static str, heading: &str) -> Option<&'static str> {
    let mut lines = text.lines().skip_while(|l| !l.starts_with(heading)).skip(1);
    lines
        .find(|l| l.starts_with("    ") && !l.trim().is_empty())
        .map(str::trim)
}

/// The paragraph that starts with `lead`, without it, its lines (the file's wrapping) joined by
/// spaces.
fn paragraph_after(text: &str, lead: &str) -> Option<String> {
    let start = text.find(lead)? + lead.len();
    let lines: Vec<&str> = text
        .get(start..)?
        .lines()
        .map(str::trim)
        .take_while(|l| !l.is_empty())
        .collect();
    Some(lines.join(" "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_geonames_credit_is_the_licence_files_line() {
        assert_eq!(
            geonames_credit(),
            "City locations: GeoNames (geonames.org), CC BY 4.0. Modified."
        );
        assert!(
            CITIES_LICENCE
                .lines()
                .any(|l| l == format!("    {}", geonames_credit()))
        );
    }

    #[test]
    fn the_usgs_acknowledgment_is_the_licence_files_paragraph() {
        let ack = usgs_gnis_acknowledgment();
        assert!(ack.starts_with("US populated places from the U.S. Geological Survey"));
        assert!(ack.ends_with("U.S. Board on Geographic Names."));
        assert!(!ack.contains('\n'));
    }

    #[test]
    fn only_geonames_requires_a_credit() {
        let credits = data_credits();
        let required: Vec<_> = credits
            .iter()
            .filter(|c| c.attribution_required)
            .map(|c| c.id)
            .collect();
        assert_eq!(required, ["geonames"]);
        assert!(credits.iter().all(|c| !c.notice.is_empty()));
    }
}
