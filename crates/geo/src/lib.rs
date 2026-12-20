//! Geography for maps (`docs/spikes/maps.md`).
//!
//! - [`Role`]: the geographic roles Tableau assigns to a field (`column@semantic-role`), ordered
//!   from coarse to fine, and the step of the maps plan that covers each.
//! - [`census`]: a profile of every map worksheet of a workbook, read from the workbook XML,
//!   and the portfolio counts over many workbooks.
//! - [`gazetteer`]: the open gazetteer bundled with the tool (Natural Earth, public domain) and
//!   the matching rule a member is resolved with.
//! - [`credits`]: the bundled data's licences and the credit each asks for.
//! - [`shapes`]: the outlines of areas a filled map draws, simplified for the app.
//! - [`outlines`]: the kit's outlines read back by gazetteer id, for gate G1's rule.

pub mod census;
pub mod credits;
pub mod gazetteer;
pub mod outlines;
pub mod shapes;

use serde::Serialize;

/// A geographic role, as `column@semantic-role` names it (`[State].[Name]`, `[Country].[ISO3166_2]`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "camelCase", tag = "kind", content = "name")]
pub enum Role {
    /// Country or region, by name or ISO 3166 code.
    Country,
    /// First-level region: state or province.
    State,
    /// A NUTS region (Europe).
    Nuts,
    /// A US core-based statistical area (`[CMSA]`).
    Cbsa,
    /// A US congressional district.
    CongressionalDistrict,
    /// A county.
    County,
    /// A telephone area code.
    AreaCode,
    /// A city.
    City,
    /// A postal code (ZIP code).
    PostalCode,
    /// An airport.
    Airport,
    /// A latitude the author supplies (`[Geographical].[Latitude]`).
    Latitude,
    /// A longitude the author supplies (`[Geographical].[Longitude]`).
    Longitude,
    /// Any other role: a custom geocoding role or one this list does not know.
    Other(String),
}

impl Role {
    /// The role a `semantic-role` value names; `None` when it is empty.
    #[must_use]
    pub fn from_semantic_role(value: &str) -> Option<Self> {
        let value = value.trim();
        if value.is_empty() {
            return None;
        }
        let class = value
            .strip_prefix('[')
            .and_then(|v| v.split_once(']'))
            .map_or(value, |(class, _)| class);
        let attribute = value
            .rsplit_once("].[")
            .map(|(_, a)| a.trim_end_matches(']'))
            .unwrap_or_default();
        Some(match class.to_ascii_lowercase().as_str() {
            "country" => Self::Country,
            "state" => Self::State,
            "county" => Self::County,
            "city" => Self::City,
            "zipcode" | "postalcode" => Self::PostalCode,
            "airport" => Self::Airport,
            "areacode" => Self::AreaCode,
            "cmsa" | "cbsa" | "msa" => Self::Cbsa,
            "congressionaldistrict" | "congress" => Self::CongressionalDistrict,
            c if c.starts_with("nuts") => Self::Nuts,
            "geographical" if attribute.eq_ignore_ascii_case("latitude") => Self::Latitude,
            "geographical" if attribute.eq_ignore_ascii_case("longitude") => Self::Longitude,
            _ => Self::Other(class.to_owned()),
        })
    }

    /// Whether the role names a place Tableau geocodes (every role but the author's own
    /// coordinates).
    #[must_use]
    pub fn is_place(&self) -> bool {
        !matches!(self, Self::Latitude | Self::Longitude)
    }

    /// How fine the role is: a finer role is the one Tableau places a mark at when several are in
    /// the view (a city within its state within its country).
    #[must_use]
    pub fn fineness(&self) -> u8 {
        match self {
            Self::Country => 0,
            Self::State => 1,
            Self::Nuts | Self::Cbsa | Self::CongressionalDistrict | Self::AreaCode => 2,
            Self::County => 3,
            Self::City => 4,
            Self::PostalCode => 5,
            Self::Airport => 6,
            Self::Latitude | Self::Longitude | Self::Other(_) => 7,
        }
    }

    /// The level of the bundled gazetteer ([`gazetteer::LEVELS`]) that places the role, when it
    /// holds it.
    #[must_use]
    pub fn level(&self) -> Option<&'static str> {
        match self {
            Self::Country => Some("country"),
            Self::State => Some("state"),
            Self::City => Some("city"),
            Self::PostalCode => Some("postal"),
            Self::County => Some("county"),
            Self::Cbsa => Some("cbsa"),
            _ => None,
        }
    }

    /// A short name for reports.
    #[must_use]
    pub fn label(&self) -> String {
        match self {
            Self::Country => "country".to_owned(),
            Self::State => "state/province".to_owned(),
            Self::Nuts => "NUTS".to_owned(),
            Self::Cbsa => "CBSA/MSA".to_owned(),
            Self::CongressionalDistrict => "congressional district".to_owned(),
            Self::County => "county".to_owned(),
            Self::AreaCode => "area code".to_owned(),
            Self::City => "city".to_owned(),
            Self::PostalCode => "postal code".to_owned(),
            Self::Airport => "airport".to_owned(),
            Self::Latitude => "latitude (author)".to_owned(),
            Self::Longitude => "longitude (author)".to_owned(),
            Self::Other(_) => "custom/other".to_owned(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Role;

    #[test]
    fn roles_from_semantic_role() {
        assert_eq!(
            Role::from_semantic_role("[State].[Name]"),
            Some(Role::State)
        );
        assert_eq!(
            Role::from_semantic_role("[Country].[ISO3166_2]"),
            Some(Role::Country)
        );
        assert_eq!(
            Role::from_semantic_role("[ZipCode].[Name]"),
            Some(Role::PostalCode)
        );
        assert_eq!(
            Role::from_semantic_role("[Geographical].[Latitude]"),
            Some(Role::Latitude)
        );
        assert_eq!(
            Role::from_semantic_role("[Regions].[Name]"),
            Some(Role::Other("Regions".to_owned()))
        );
        assert_eq!(Role::from_semantic_role(""), None);
        assert!(Role::City.fineness() > Role::State.fineness());
    }
}
