//! The open gazetteer a generated coordinate is looked up in (`docs/spikes/maps.md`, "The data
//! path"), and the rule a member is matched by.
//!
//! The bundled files, each entry tagged with its source ([`Entry::source`]):
//!
//! | File | Level | Source | Licence |
//! |---|---|---|---|
//! | `data/gazetteer.tsv` | every country (admin-0) and first-level region (admin-1), at the centroid of its largest part | Natural Earth 10m | public domain (`data/LICENSE-natural-earth.md`) |
//! | `data/aliases.tsv` | spellings of countries the files above miss, each with where it comes from | written by hand | public domain (facts) |
//! | `data/us-places.tsv` | US cities: incorporated places, census-designated places and New England towns, at their internal points | US Census Bureau gazetteer files, 2023 | public domain (`data/LICENSE-us-census.md`) |
//! | `data/us-postal.tsv` | US postal codes: ZIP Code Tabulation Areas, at their internal points | US Census Bureau gazetteer files, 2023 | public domain (`data/LICENSE-us-census.md`) |
//! | `data/us-counties.tsv` | US counties and county equivalents, under their state, at their internal points | US Census Bureau gazetteer files, 2023 | public domain (`data/LICENSE-us-census.md`) |
//! | `data/us-cbsa.tsv` | US core-based statistical areas (metropolitan and micropolitan), at their internal points | US Census Bureau gazetteer files, 2023 | public domain (`data/LICENSE-us-census.md`) |
//! | `data/cities.tsv` | cities of 15,000 people or more outside the US | GeoNames | CC BY 4.0, attribution required (`data/LICENSE-geonames.md`) |
//! | `data/us-gnis.tsv.gz` | US populated places under a (state, name) the files above do not hold: the second tier of a US city with its state | USGS GNIS, Domestic Names | public domain (`data/LICENSE-usgs-gnis.md`) |
//!
//! So a US member resolves from public-domain sources only. All but the aliases are written by
//! `cargo xtask maps gazetteer` from the downloaded files, the second tier by
//! `cargo xtask maps gnis`.
//!
//! **The second tier** ([`source::USGS_GNIS`]) holds only the (state, name) keys of US cities the
//! first does not, so a member is matched by one tier or the other, never both. It is read only
//! for a city whose state is in the view: a city alone, or within a default country, matches the
//! first tier only, because a small place's name alone is rarely one place. A name with several
//! populated places in its state is ambiguous, as in the first tier: never the first of them.
//!
//! The rule ([`Gazetteer::resolve`]): a member matches an entry of its level when its match key
//! ([`match_key`]) is one of the entry's spellings and, when the view holds the parent member (the
//! country of a state), the parent's match key is one of the parent entry's spellings. Exactly one
//! entry resolves the member; none or several leave it unresolved, as Tableau leaves a member it
//! cannot place unknown. [`Gazetteer::staged_rows`] is the same rule as a table: the derive step
//! joins on it with `lower(trim(member))` ([`rfm_ir::plan::ColumnDefinition::Geocode`]).

use std::collections::{BTreeMap, BTreeSet};

/// The name of the staged gazetteer table ([`Gazetteer::staged_rows`]) the derive step reads.
pub const TABLE: &str = "rfm_gazetteer";

/// The Spark schema of [`Gazetteer::staged_tsv`].
pub const STAGED_SCHEMA: &str = "level STRING, parent_key STRING, key STRING, area STRING, \
                                 latitude DOUBLE, longitude DOUBLE, country STRING";

/// The bundled gazetteer, as written by `cargo xtask maps gazetteer`.
pub const BUNDLED: &str = include_str!("../data/gazetteer.tsv");

/// The bundled cities outside the US, as written by `cargo xtask maps gazetteer --geonames`.
pub const CITIES: &str = include_str!("../data/cities.tsv");

/// The bundled US cities, as written by `cargo xtask maps gazetteer --us-census`.
pub const US_PLACES: &str = include_str!("../data/us-places.tsv");

/// The bundled US postal codes, as written by `cargo xtask maps gazetteer --us-census`.
pub const US_POSTAL: &str = include_str!("../data/us-postal.tsv");

/// The bundled US counties, as written by `cargo xtask maps us-areas`.
pub const US_COUNTIES: &str = include_str!("../data/us-counties.tsv");

/// The bundled US core-based statistical areas, as written by `cargo xtask maps us-areas`.
pub const US_CBSA: &str = include_str!("../data/us-cbsa.tsv");

/// The bundled US populated places of the second tier, gzip'd, as written by
/// `cargo xtask maps gnis`: the same columns as [`US_PLACES`].
pub const US_GNIS: &[u8] = include_bytes!("../data/us-gnis.tsv.gz");

/// The licence of the USGS's Geographic Names Information System (public domain).
pub const US_GNIS_LICENCE: &str = include_str!("../data/LICENSE-usgs-gnis.md");

/// The level of the staged rows of the second tier ([`Gazetteer::staged_rows`]): a US city keyed
/// by its state's id, not by the state's spellings; the derive step joins it to the state's
/// spellings ([`source::USGS_GNIS`]).
pub const CITY_IN_STATE: &str = "cityInState";

/// Spellings the generated files miss: `level, spelling, target level, target id, source`.
pub const ALIASES: &str = include_str!("../data/aliases.tsv");

/// The licence of the US Census Bureau's files (public domain).
pub const US_CENSUS_LICENCE: &str = include_str!("../data/LICENSE-us-census.md");

/// The licence of the bundled countries and regions (public domain).
pub const LICENCE: &str = include_str!("../data/LICENSE-natural-earth.md");

/// The licence and attribution of the bundled cities (CC BY 4.0).
pub const CITIES_LICENCE: &str = include_str!("../data/LICENSE-geonames.md");

/// The levels of the gazetteer, coarse to fine; a member's parent is at [`parent_level`].
pub const LEVELS: [&str; 6] = ["country", "state", "cbsa", "county", "city", "postal"];

/// The level of a member's parent: a state's country, a city's or a county's state. A country
/// has none, and a postal code and a core-based statistical area are looked up alone (the bundled
/// ones are the US's only, a code is unique within them, and a CBSA's name carries its states).
#[must_use]
pub fn parent_level(level: &str) -> Option<&'static str> {
    match level {
        "state" => Some("country"),
        "city" | "county" => Some("state"),
        _ => None,
    }
}

/// Where an entry comes from.
pub mod source {
    /// Natural Earth (public domain).
    pub const NATURAL_EARTH: &str = "naturalEarth";
    /// The hand-written aliases (`data/aliases.tsv`).
    pub const ALIAS: &str = "alias";
    /// The US Census Bureau's gazetteer files (public domain).
    pub const US_CENSUS: &str = "usCensus";
    /// GeoNames (CC BY 4.0, attribution required).
    pub const GEONAMES: &str = "geonames";
    /// The USGS's Geographic Names Information System, populated places (public domain): the
    /// second tier of a US city with its state ([`super::US_GNIS`]).
    pub const USGS_GNIS: &str = "usgsGnis";
}

/// The pattern (a Spark SQL `RLIKE`) the area id of a city placed by GeoNames matches, and no
/// other city's: a GeoNames id is digits only, a US place's a letter and digits ([`Entry::id`]).
/// The derive step counts by it the members a GeoNames city places, which decides a map's credit
/// (`crate::credits`).
pub const GEONAMES_CITY_AREA: &str = "^[0-9]+$";

/// Whether the area id of a city is a GeoNames id ([`GEONAMES_CITY_AREA`]).
#[must_use]
pub fn is_geonames_city_area(id: &str) -> bool {
    !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit())
}

/// One place of the gazetteer.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    /// `country`, `state`, `cbsa`, `county`, `city` or `postal`.
    pub level: String,
    /// The id: the ISO 3166-1 numeric code of a country (its Natural Earth code when it has
    /// none), the ISO 3166-2 code of a region (its Natural Earth code when it has none), the
    /// GeoNames id of a city outside the US, `P` and the Census GEOID of a US place (`T` and
    /// the GEOID of a New England town), the code of a US postal code, `USC-` and the Census
    /// GEOID of a US county, `USM-` and the code of a US core-based statistical area (the prefix
    /// before the `-` names the outline file an app loads, as a region's country code does).
    pub id: String,
    /// Where it comes from ([`source`]).
    pub source: &'static str,
    /// The parent's id (a region's country, a city's or a county's region); empty for a country,
    /// a core-based statistical area, and a city whose region Natural Earth does not hold.
    pub parent: String,
    /// The latitude of the centroid of the largest part, in degrees.
    pub latitude: f64,
    /// The longitude of the centroid of the largest part, in degrees.
    pub longitude: f64,
    /// The spellings, as match keys, sorted.
    pub spellings: BTreeSet<String>,
}

/// How a member resolves.
#[derive(Debug, Clone, PartialEq)]
pub enum Resolution<'a> {
    /// Exactly one entry.
    Resolved(&'a Entry),
    /// No entry matches.
    Unresolved,
    /// Several entries match (the same name in several countries, with no country in the view).
    Ambiguous(usize),
}

/// The gazetteer, indexed by level and spelling.
#[derive(Debug, Clone, Default)]
pub struct Gazetteer {
    entries: Vec<Entry>,
    by_key: BTreeMap<(String, String), Vec<usize>>,
    /// Each region's country.
    state_countries: BTreeMap<String, String>,
    /// The ids of the countries.
    countries: BTreeSet<String>,
}

/// The key a member is matched by: trimmed and lower-cased, as Spark's `lower(trim(x))` makes it.
#[must_use]
pub fn match_key(text: &str) -> String {
    text.trim().to_lowercase()
}

/// `text` with the accents of Latin letters removed (`Québec` gives `Quebec`): a spelling the
/// gazetteer also holds, for data that drops accents.
#[must_use]
pub fn fold(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' | 'ă' | 'ą' => 'a',
            'À' | 'Á' | 'Â' | 'Ã' | 'Ä' | 'Å' | 'Ā' | 'Ă' | 'Ą' => 'A',
            'ç' | 'ć' | 'č' | 'ĉ' | 'ċ' => 'c',
            'Ç' | 'Ć' | 'Č' | 'Ĉ' | 'Ċ' => 'C',
            'ď' | 'đ' => 'd',
            'Ď' | 'Đ' => 'D',
            'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ė' | 'ę' | 'ě' => 'e',
            'È' | 'É' | 'Ê' | 'Ë' | 'Ē' | 'Ė' | 'Ę' | 'Ě' => 'E',
            'ğ' | 'ģ' => 'g',
            'Ğ' | 'Ģ' => 'G',
            'ì' | 'í' | 'î' | 'ï' | 'ī' | 'į' | 'ı' => 'i',
            'Ì' | 'Í' | 'Î' | 'Ï' | 'Ī' | 'Į' | 'İ' => 'I',
            'ķ' => 'k',
            'Ķ' => 'K',
            'ł' | 'ļ' | 'ľ' | 'ĺ' => 'l',
            'Ł' | 'Ļ' | 'Ľ' | 'Ĺ' => 'L',
            'ñ' | 'ń' | 'ň' | 'ņ' => 'n',
            'Ñ' | 'Ń' | 'Ň' | 'Ņ' => 'N',
            'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' | 'ő' => 'o',
            'Ò' | 'Ó' | 'Ô' | 'Õ' | 'Ö' | 'Ø' | 'Ō' | 'Ő' => 'O',
            'ř' | 'ŕ' => 'r',
            'Ř' | 'Ŕ' => 'R',
            'ś' | 'š' | 'ş' | 'ș' => 's',
            'Ś' | 'Š' | 'Ş' | 'Ș' => 'S',
            'ť' | 'ţ' | 'ț' => 't',
            'Ť' | 'Ţ' | 'Ț' => 'T',
            'ù' | 'ú' | 'û' | 'ü' | 'ū' | 'ů' | 'ű' | 'ų' => 'u',
            'Ù' | 'Ú' | 'Û' | 'Ü' | 'Ū' | 'Ů' | 'Ű' | 'Ų' => 'U',
            'ý' | 'ÿ' => 'y',
            'Ý' | 'Ÿ' => 'Y',
            'ž' | 'ź' | 'ż' => 'z',
            'Ž' | 'Ź' | 'Ż' => 'Z',
            other => other,
        })
        .collect()
}

/// An error reading a gazetteer file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseError {
    /// The 1-based line; 0 when a gzip'd file cannot be decompressed.
    pub line: usize,
}

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "gazetteer line {} is malformed", self.line)
    }
}

impl std::error::Error for ParseError {}

/// The text of a gzip'd bundled file; an unreadable one is malformed at line 0.
fn gunzip(bytes: &[u8]) -> Result<String, ParseError> {
    use std::io::Read as _;
    let mut text = String::new();
    flate2::read::GzDecoder::new(bytes)
        .read_to_string(&mut text)
        .map_err(|_| ParseError { line: 0 })?;
    Ok(text)
}

impl Gazetteer {
    /// The bundled gazetteer.
    ///
    /// # Errors
    ///
    /// The bundled file is malformed (a test keeps it well formed).
    pub fn bundled() -> Result<Self, ParseError> {
        let mut entries = Self::first_tier_entries()?;
        entries.extend(Self::parse_from(&gunzip(US_GNIS)?, source::USGS_GNIS)?);
        Ok(Self::new(entries))
    }

    /// The bundled gazetteer without its second tier ([`US_GNIS`]): the keys the second tier
    /// must not hold.
    ///
    /// # Errors
    ///
    /// A bundled file is malformed (a test keeps them well formed).
    pub fn first_tier() -> Result<Self, ParseError> {
        Ok(Self::new(Self::first_tier_entries()?))
    }

    fn first_tier_entries() -> Result<Vec<Entry>, ParseError> {
        let mut entries = Self::parse_from(BUNDLED, source::NATURAL_EARTH)?;
        entries.extend(Self::parse_from(US_PLACES, source::US_CENSUS)?);
        entries.extend(Self::parse_from(US_POSTAL, source::US_CENSUS)?);
        entries.extend(Self::parse_from(US_COUNTIES, source::US_CENSUS)?);
        entries.extend(Self::parse_from(US_CBSA, source::US_CENSUS)?);
        entries.extend(Self::parse_from(CITIES, source::GEONAMES)?);
        let aliased = aliases(ALIASES, &entries)?;
        entries.extend(aliased);
        Ok(entries)
    }

    /// A gazetteer from its file: a header line, then one line per entry of tab-separated
    /// `level, id, parent, latitude, longitude, spellings` with the spellings separated by `|`.
    ///
    /// # Errors
    ///
    /// A line has the wrong number of fields or a coordinate is not a number.
    pub fn parse(text: &str) -> Result<Self, ParseError> {
        Ok(Self::new(Self::parse_from(text, source::NATURAL_EARTH)?))
    }

    fn parse_from(text: &str, source: &'static str) -> Result<Vec<Entry>, ParseError> {
        let mut entries = Vec::new();
        for (i, line) in text.lines().enumerate().skip(1) {
            if line.trim().is_empty() {
                continue;
            }
            let fields: Vec<&str> = line.split('\t').collect();
            let error = ParseError { line: i + 1 };
            let [level, id, parent, latitude, longitude, spellings] = fields.as_slice() else {
                return Err(error);
            };
            entries.push(Entry {
                level: (*level).to_owned(),
                id: (*id).to_owned(),
                source,
                parent: (*parent).to_owned(),
                latitude: latitude.parse().map_err(|_| error.clone())?,
                longitude: longitude.parse().map_err(|_| error.clone())?,
                spellings: spellings.split('|').map(match_key).collect(),
            });
        }
        Ok(entries)
    }

    /// A gazetteer of these entries.
    #[must_use]
    pub fn new(entries: Vec<Entry>) -> Self {
        let mut by_key: BTreeMap<(String, String), Vec<usize>> = BTreeMap::new();
        let mut state_countries = BTreeMap::new();
        let mut countries = BTreeSet::new();
        for (i, e) in entries.iter().enumerate() {
            for s in &e.spellings {
                by_key
                    .entry((e.level.clone(), s.clone()))
                    .or_default()
                    .push(i);
            }
            match e.level.as_str() {
                "state" if !e.parent.is_empty() => {
                    state_countries
                        .entry(e.id.clone())
                        .or_insert_with(|| e.parent.clone());
                }
                "country" => {
                    countries.insert(e.id.clone());
                }
                _ => {}
            }
        }
        Self {
            entries,
            by_key,
            state_countries,
            countries,
        }
    }

    /// The bundled gazetteer, read once per process ([`Gazetteer::bundled`]); `None` when the
    /// bundled files are malformed (a test keeps them well formed).
    #[must_use]
    pub fn shared() -> Option<&'static Self> {
        static SHARED: std::sync::OnceLock<Option<Gazetteer>> = std::sync::OnceLock::new();
        SHARED.get_or_init(|| Self::bundled().ok()).as_ref()
    }

    /// The countries and regions of the bundled gazetteer with their aliases, read once per
    /// process: the small part a plan needs to name a workbook's default country. `None` when
    /// the bundled files are malformed (a test keeps them well formed).
    #[must_use]
    pub fn regions() -> Option<&'static Self> {
        static REGIONS: std::sync::OnceLock<Option<Gazetteer>> = std::sync::OnceLock::new();
        REGIONS
            .get_or_init(|| {
                let mut entries = Self::parse_from(BUNDLED, source::NATURAL_EARTH).ok()?;
                let regional: String = ALIASES
                    .lines()
                    .enumerate()
                    .filter(|(i, l)| {
                        *i == 0 || matches!(l.split('\t').nth(2), Some("country" | "state"))
                    })
                    .map(|(_, l)| format!("{l}\n"))
                    .collect();
                let aliased = aliases(&regional, &entries).ok()?;
                entries.extend(aliased);
                Some(Self::new(entries))
            })
            .as_ref()
    }

    /// The entries.
    #[must_use]
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    fn candidates(&self, level: &str, text: &str) -> &[usize] {
        self.by_key
            .get(&(level.to_owned(), match_key(text)))
            .map_or(&[], Vec::as_slice)
    }

    /// The entries of `level` that `text` is a spelling of, whatever their parent.
    #[must_use]
    pub fn spelled(&self, level: &str, text: &str) -> Vec<&Entry> {
        self.candidates(level, text)
            .iter()
            .filter_map(|i| self.entries.get(*i))
            .collect()
    }

    /// The entry a member of `level` names, within the parent member when the view holds one.
    #[must_use]
    pub fn resolve(&self, level: &str, member: &str, parent: Option<&str>) -> Resolution<'_> {
        let parents: Option<BTreeSet<&str>> = parent_level(level).zip(parent).map(|(pl, p)| {
            self.candidates(pl, p)
                .iter()
                .filter_map(|i| self.entries.get(*i))
                .map(|e| e.id.as_str())
                .collect()
        });
        let found: Vec<&Entry> = self
            .candidates(level, member)
            .iter()
            .filter_map(|i| self.entries.get(*i))
            .filter(|e| match &parents {
                Some(p) => p.contains(e.parent.as_str()),
                None => e.source != source::USGS_GNIS,
            })
            .collect();
        match found.as_slice() {
            [] => Resolution::Unresolved,
            [one] => Resolution::Resolved(one),
            many => Resolution::Ambiguous(many.len()),
        }
    }

    /// [`Gazetteer::resolve`] within the country a workbook names as its locations' default
    /// (Tableau's "Edit Locations", saved as the data source's `<semantic-values>`), when the
    /// view holds no parent: only the places of that country match, as Edit Locations offers
    /// only them. A default that names no country of the gazetteer leaves the rule as
    /// [`Gazetteer::resolve`]; a country member is never narrowed.
    #[must_use]
    pub fn resolve_in(
        &self,
        level: &str,
        member: &str,
        parent: Option<&str>,
        country: Option<&str>,
    ) -> Resolution<'_> {
        let (None, Some(country)) = (parent, country) else {
            return self.resolve(level, member, parent);
        };
        if level == "country" {
            return self.resolve(level, member, parent);
        }
        let Some(country) = self.country_id(country) else {
            return self.resolve(level, member, parent);
        };
        let found: Vec<&Entry> = self
            .candidates(level, member)
            .iter()
            .filter_map(|i| self.entries.get(*i))
            .filter(|e| e.source != source::USGS_GNIS && self.country_of(e) == Some(country))
            .collect();
        match found.as_slice() {
            [] => Resolution::Unresolved,
            [one] => Resolution::Resolved(one),
            many => Resolution::Ambiguous(many.len()),
        }
    }

    /// The id of the country this name (any spelling of the gazetteer) is, when exactly one.
    #[must_use]
    pub fn country_id(&self, name: &str) -> Option<&str> {
        match self.resolve("country", name, None) {
            Resolution::Resolved(e) => Some(e.id.as_str()),
            _ => None,
        }
    }

    /// The id of the country an entry lies in: a region's parent; a city's or a county's region's
    /// country, or a city's parent when that is a country (a city whose region Natural Earth does
    /// not hold); the US for a postal code and a core-based statistical area.
    #[must_use]
    pub fn country_of<'e>(&'e self, entry: &'e Entry) -> Option<&'e str> {
        match entry.level.as_str() {
            "country" => Some(entry.id.as_str()),
            "state" => Some(entry.parent.as_str()),
            "postal" | "cbsa" => Some("840"),
            _ => self
                .state_countries
                .get(&entry.parent)
                .map(String::as_str)
                .or_else(|| {
                    self.countries
                        .contains(&entry.parent)
                        .then_some(entry.parent.as_str())
                }),
        }
    }

    /// [`Gazetteer::staged_rows`] as the file the derive step reads ([`TABLE`],
    /// [`STAGED_SCHEMA`]): UTF-8, tab-separated, a header row, no quoting. A spelling that holds
    /// a tab or a line break (none does in the bundled data) is left out rather than quoted.
    #[must_use]
    pub fn staged_tsv(&self) -> String {
        use std::fmt::Write as _;
        let mut out = String::from("level\tparent_key\tkey\tarea\tlatitude\tlongitude\tcountry\n");
        let clean = |s: &str| !s.contains(['\t', '\n', '\r']);
        for r in self.staged_rows() {
            if clean(&r.parent_key) && clean(&r.key) && clean(&r.area) {
                let _ = writeln!(
                    out,
                    "{}\t{}\t{}\t{}\t{}\t{}\t{}",
                    r.level, r.parent_key, r.key, r.area, r.latitude, r.longitude, r.country
                );
            }
        }
        out
    }

    /// The gazetteer as the table the derive step joins on: per entry, one row per spelling of
    /// the entry and (for a region) per spelling of its country, so that the lookup is one
    /// equality on each key. Columns: `level, parent_key, key, area, latitude, longitude,
    /// country`; a country's `parent_key` is empty, and `country` is the id of the country the
    /// entry lies in ([`Gazetteer::country_of`]; empty when unknown). An entry of the second tier
    /// ([`source::USGS_GNIS`]) is one row per spelling at level [`CITY_IN_STATE`] with its state's
    /// id as `parent_key`: the derive step joins it to the state's spellings, so the table does
    /// not hold one row per spelling of the state.
    #[must_use]
    pub fn staged_rows(&self) -> Vec<StagedRow> {
        // An alias is an entry of its own with its target's id: a parent's spellings are those
        // of every entry with its id.
        let mut spellings: BTreeMap<(&str, &str), BTreeSet<String>> = BTreeMap::new();
        for e in &self.entries {
            spellings
                .entry((e.level.as_str(), e.id.as_str()))
                .or_default()
                .extend(e.spellings.iter().cloned());
        }
        let none = BTreeSet::from([String::new()]);
        let mut rows = Vec::new();
        for e in &self.entries {
            if e.source == source::USGS_GNIS {
                // Keyed by the state's id: the derive step joins it to the state's spellings.
                let country = self.country_of(e).unwrap_or_default();
                rows.extend(e.spellings.iter().map(|key| StagedRow {
                    level: CITY_IN_STATE.to_owned(),
                    parent_key: e.parent.clone(),
                    key: key.clone(),
                    area: e.id.clone(),
                    latitude: e.latitude,
                    longitude: e.longitude,
                    country: country.to_owned(),
                }));
                continue;
            }
            let parent_keys = parent_level(&e.level)
                .and_then(|l| spellings.get(&(l, e.parent.as_str())))
                .unwrap_or(&none);
            let country = self.country_of(e).unwrap_or_default();
            for parent_key in parent_keys {
                for key in &e.spellings {
                    rows.push(StagedRow {
                        level: e.level.clone(),
                        parent_key: parent_key.clone(),
                        key: key.clone(),
                        area: e.id.clone(),
                        latitude: e.latitude,
                        longitude: e.longitude,
                        country: country.to_owned(),
                    });
                }
            }
        }
        rows
    }
}

/// The entries the aliases add (`data/aliases.tsv`: a header line, then tab-separated `level,
/// spelling, target level, target id, source`). An alias at its target's level adds a spelling
/// to a copy of the target; at another level (a territory ISO 3166-1 names as a country that
/// Natural Earth holds as a region) it places the spelling at the target's point and outline.
fn aliases(text: &str, entries: &[Entry]) -> Result<Vec<Entry>, ParseError> {
    let mut out = Vec::new();
    for (i, line) in text.lines().enumerate().skip(1) {
        if line.trim().is_empty() {
            continue;
        }
        let error = ParseError { line: i + 1 };
        let [level, spelling, target_level, target_id, _source] =
            line.split('\t').collect::<Vec<_>>()[..]
        else {
            return Err(error);
        };
        let target = entries
            .iter()
            .find(|e| e.level == target_level && e.id == target_id)
            .ok_or(error)?;
        let parent = if level == target_level {
            target.parent.clone()
        } else {
            String::new()
        };
        let spellings = [match_key(spelling), match_key(&fold(spelling))];
        // Several spellings of one target are one entry, so that none of them is ambiguous.
        if let Some(e) = out
            .iter_mut()
            .find(|e: &&mut Entry| e.level == level && e.id == target.id)
        {
            e.spellings.extend(spellings);
            continue;
        }
        out.push(Entry {
            level: level.to_owned(),
            id: target.id.clone(),
            source: source::ALIAS,
            parent,
            latitude: target.latitude,
            longitude: target.longitude,
            spellings: BTreeSet::from(spellings),
        });
    }
    Ok(out)
}

/// A row of the staged gazetteer table ([`Gazetteer::staged_rows`]).
#[derive(Debug, Clone, PartialEq)]
pub struct StagedRow {
    /// `country` or `state`.
    pub level: String,
    /// A spelling of the parent (empty for a country).
    pub parent_key: String,
    /// A spelling of the entry.
    pub key: String,
    /// The entry's id.
    pub area: String,
    /// Latitude, degrees.
    pub latitude: f64,
    /// Longitude, degrees.
    pub longitude: f64,
    /// The id of the country the entry lies in; empty when unknown.
    pub country: String,
}

#[cfg(test)]
mod tests {
    use super::{CITY_IN_STATE, Entry, Gazetteer, Resolution, fold, match_key, source};

    #[test]
    fn a_city_is_placed_by_geonames_exactly_when_its_area_id_is_digits() {
        let g = Gazetteer::bundled().expect("well formed");
        let geonames: std::collections::BTreeSet<&str> = g
            .entries()
            .iter()
            .filter(|e| e.source == source::GEONAMES)
            .map(|e| e.id.as_str())
            .collect();
        assert!(geonames.len() > 30_000);
        let mut cities = 0;
        for e in g.entries().iter().filter(|e| e.level == "city") {
            cities += 1;
            // An alias is placed at its target's point.
            let by_geonames = e.source == source::GEONAMES
                || (e.source == source::ALIAS && geonames.contains(e.id.as_str()));
            assert_eq!(
                super::is_geonames_city_area(&e.id),
                by_geonames,
                "{} {} ({})",
                e.level,
                e.id,
                e.source
            );
        }
        assert!(cities > 200_000, "{cities}");
        assert_eq!(super::GEONAMES_CITY_AREA, "^[0-9]+$");
    }

    #[test]
    fn the_bundled_gazetteer_parses_and_resolves() {
        let g = Gazetteer::bundled().expect("well formed");
        let regions = Gazetteer::regions().expect("the regional part is well formed");
        assert_eq!(regions.country_id("United States"), Some("840"));
        assert!(Gazetteer::shared().is_some());
        assert!(g.entries().iter().filter(|e| e.level == "country").count() > 200);
        assert!(g.entries().iter().filter(|e| e.level == "state").count() > 4000);
        let Resolution::Resolved(us) = g.resolve("country", "United States", None) else {
            panic!("a country by its usual name resolves");
        };
        assert_eq!(us.id, "840");
        assert!(
            matches!(g.resolve("country", " us ", None), Resolution::Resolved(e) if e.id == "840")
        );
        let Resolution::Resolved(wa) = g.resolve("state", "Washington", Some("United States"))
        else {
            panic!("a state within its country resolves");
        };
        assert_eq!(wa.id, "US-WA");
        assert!((wa.latitude - 47.4).abs() < 1.0 && (wa.longitude + 120.5).abs() < 1.5);
        assert!(
            matches!(g.resolve("state", "WA", Some("US")), Resolution::Resolved(e) if e.id == "US-WA")
        );
        assert_eq!(
            g.resolve("state", "Atlantis", Some("US")),
            Resolution::Unresolved
        );
        let Resolution::Resolved(city) = g.resolve("city", "Portland", Some("Oregon")) else {
            panic!("a city within its region resolves");
        };
        assert!((city.latitude - 45.52).abs() < 0.1 && (city.longitude + 122.68).abs() < 0.1);
        assert!(
            matches!(g.resolve("city", "Portland", Some("Maine")), Resolution::Resolved(e) if e.latitude < 44.0)
        );
        assert!(matches!(
            g.resolve("state", "Quebec", Some("Canada")),
            Resolution::Resolved(e) if e.id == "CA-QC"
        ));
    }

    #[test]
    fn a_name_in_several_countries_without_its_country_is_ambiguous() {
        let g = Gazetteer::parse(
            "h\ncountry\t1\t\t0\t0\tA\ncountry\t2\t\t0\t0\tB\nstate\tA-X\t1\t1\t1\tNorth\nstate\tB-X\t2\t2\t2\tNorth\n",
        )
        .expect("parses");
        assert_eq!(g.resolve("state", "north", None), Resolution::Ambiguous(2));
        assert!(
            matches!(g.resolve_in("state", "north", None, Some("B")), Resolution::Resolved(e) if e.id == "B-X")
        );
        assert_eq!(
            g.resolve_in("state", "north", Some("a"), Some("B")),
            g.resolve("state", "north", Some("a"))
        );
        // Within its default country, a name of another country only is not placed.
        let g2 = Gazetteer::parse(
            "h\ncountry\t1\t\t0\t0\tA\ncountry\t2\t\t0\t0\tB\nstate\tA-X\t1\t1\t1\tNorth\nstate\tB-Y\t2\t2\t2\tSouth\n",
        )
        .expect("parses");
        assert!(matches!(
            g2.resolve("state", "north", None),
            Resolution::Resolved(_)
        ));
        assert_eq!(
            g2.resolve_in("state", "north", None, Some("B")),
            Resolution::Unresolved
        );
        // A default the gazetteer does not hold leaves the name ambiguous, never the first.
        assert_eq!(
            g.resolve_in("state", "north", None, Some("Atlantis")),
            Resolution::Ambiguous(2)
        );
        assert!(
            matches!(g.resolve("state", "North", Some("b")), Resolution::Resolved(e) if e.id == "B-X")
        );
        let rows = g.staged_rows();
        assert_eq!(rows.len(), 4);
        assert!(
            rows.iter()
                .any(|r| r.level == "state" && r.parent_key == "b" && r.key == "north")
        );
    }

    #[test]
    fn every_alias_resolves_to_exactly_its_target() {
        let g = Gazetteer::bundled().expect("well formed");
        let mut count = 0;
        for line in super::ALIASES
            .lines()
            .skip(1)
            .filter(|l| !l.trim().is_empty())
        {
            let f: Vec<&str> = line.split('\t').collect();
            let (level, spelling, target_level, target_id, source) = (f[0], f[1], f[2], f[3], f[4]);
            assert!(
                !source.trim().is_empty(),
                "{spelling}: an alias names its source"
            );
            // A city is named within its region (by the region's ISO 3166-2 code), as a view
            // that places cities holds them.
            let parent = g
                .entries()
                .iter()
                .find(|e| e.level == target_level && e.id == target_id)
                .map(|e| e.parent.as_str())
                .filter(|p| level == target_level && !p.is_empty());
            match g.resolve(level, spelling, parent) {
                Resolution::Resolved(e) => assert_eq!(e.id, target_id, "{spelling}"),
                other => panic!("{spelling}: {other:?}"),
            }
            count += 1;
        }
        assert!(count >= 8);
    }

    #[test]
    fn us_places_and_postal_codes_resolve_from_the_census() {
        let g = Gazetteer::bundled().expect("well formed");
        for (city, state) in [
            ("Saint Louis", "Missouri"),
            ("St. Louis", "MO"),
            ("Andover", "Massachusetts"),
            ("Honolulu", "Hawaii"),
            ("Saint Petersburg", "Florida"),
            ("Nashville", "Tennessee"),
            ("Seattle", "Washington"),
        ] {
            let Resolution::Resolved(e) = g.resolve("city", city, Some(state)) else {
                panic!("{city}, {state}");
            };
            assert_eq!(e.source, super::source::US_CENSUS, "{city}, {state}");
            assert_eq!(e.parent.get(..3), Some("US-"));
        }
        let Resolution::Resolved(toronto) = g.resolve("city", "Toronto", Some("Ontario")) else {
            panic!("a city outside the US still resolves from GeoNames");
        };
        assert_eq!(toronto.source, super::source::GEONAMES);
        for code in ["02134", "2134"] {
            assert!(
                matches!(g.resolve("postal", code, None), Resolution::Resolved(e) if e.id == "02134" && e.source == super::source::US_CENSUS),
                "{code}"
            );
        }
    }

    #[test]
    fn us_counties_resolve_within_their_state_and_metro_areas_by_code_or_name() {
        let g = Gazetteer::bundled().expect("well formed");
        for (county, state, id) in [
            ("Miami-Dade", "Florida", "USC-12086"),
            ("Miami-Dade County", "FL", "USC-12086"),
            ("Orange", "Florida", "USC-12095"),
            ("Orange County", "California", "USC-06059"),
            ("Richmond", "Virginia", "USC-51159"),
            ("Richmond city", "Virginia", "USC-51760"),
            ("St. Louis", "Missouri", "USC-29189"),
        ] {
            assert!(
                matches!(g.resolve("county", county, Some(state)), Resolution::Resolved(e) if e.id == id),
                "{county}, {state}"
            );
        }
        // Without its state a county name shared by several states is ambiguous, even within
        // the country.
        assert!(matches!(
            g.resolve_in("county", "Orange", None, Some("United States")),
            Resolution::Ambiguous(_)
        ));
        for name in [
            "28020",
            "Kalamazoo-Portage, MI",
            "Kalamazoo-Portage, MI Metro Area",
        ] {
            assert!(
                matches!(g.resolve("cbsa", name, None), Resolution::Resolved(e) if e.id == "USM-28020" && e.source == super::source::US_CENSUS),
                "{name}"
            );
        }
    }

    #[test]
    fn keys_fold_case_and_space() {
        assert_eq!(match_key("  New York "), "new york");
        assert_eq!(fold("Québec"), "Quebec");
    }

    fn entry(level: &str, id: &str, source: &'static str, parent: &str, name: &str) -> Entry {
        Entry {
            level: level.to_owned(),
            id: id.to_owned(),
            source,
            parent: parent.to_owned(),
            latitude: 40.0,
            longitude: -100.0,
            spellings: [match_key(name)].into(),
        }
    }

    #[test]
    fn the_second_tier_places_a_city_only_within_its_state_and_keeps_a_shared_name_ambiguous() {
        use super::source::{NATURAL_EARTH, US_CENSUS, USGS_GNIS};
        let g = Gazetteer::new(vec![
            entry("country", "840", NATURAL_EARTH, "", "Usland"),
            entry("state", "US-XA", NATURAL_EARTH, "840", "Xland"),
            entry("city", "P1", US_CENSUS, "US-XA", "Alpha"),
            entry("city", "G1", USGS_GNIS, "US-XA", "Beta"),
            entry("city", "G2", USGS_GNIS, "US-XA", "Gamma"),
            entry("city", "G3", USGS_GNIS, "US-XA", "Gamma"),
        ]);
        assert!(
            matches!(g.resolve("city", "Beta", Some("Xland")), Resolution::Resolved(e) if e.id == "G1")
        );
        // Without its state, or within a default country only, the second tier is not read.
        assert_eq!(g.resolve("city", "Beta", None), Resolution::Unresolved);
        assert_eq!(
            g.resolve_in("city", "Beta", None, Some("Usland")),
            Resolution::Unresolved
        );
        assert!(matches!(
            g.resolve_in("city", "Alpha", None, Some("Usland")),
            Resolution::Resolved(e) if e.id == "P1"
        ));
        // Two populated places of one name in one state: ambiguous, never the first.
        assert_eq!(
            g.resolve("city", "Gamma", Some("Xland")),
            Resolution::Ambiguous(2)
        );
        let rows = g.staged_rows();
        let second: Vec<_> = rows.iter().filter(|r| r.level == CITY_IN_STATE).collect();
        assert_eq!(second.len(), 3, "{rows:#?}");
        assert!(
            second
                .iter()
                .all(|r| r.parent_key == "US-XA" && r.country == "840")
        );
        assert!(
            rows.iter()
                .any(|r| r.level == "city" && r.key == "alpha" && r.parent_key == "xland")
        );
    }

    #[test]
    fn the_bundled_second_tier_holds_only_keys_the_first_does_not() {
        let g = Gazetteer::bundled().expect("well formed");
        let first = Gazetteer::first_tier().expect("well formed");
        let second: Vec<&Entry> = g
            .entries()
            .iter()
            .filter(|e| e.source == super::source::USGS_GNIS)
            .collect();
        assert!(second.len() > 100_000, "{}", second.len());
        for e in &second {
            assert_eq!(e.level, "city");
            assert!(
                e.id.starts_with('G') && e.parent.starts_with("US-"),
                "{e:?}"
            );
            for s in &e.spellings {
                assert!(
                    !first
                        .spelled("city", s)
                        .iter()
                        .any(|f| f.parent == e.parent),
                    "{e:?}"
                );
            }
        }
        assert_eq!(
            first.entries().len() + second.len(),
            g.entries().len(),
            "the first tier is the bundled gazetteer without the second"
        );
        assert!(super::US_GNIS_LICENCE.contains("public domain"));
        assert!(super::US_GNIS_LICENCE.contains("https://prd-tnm.s3.amazonaws.com/"));
    }
}
