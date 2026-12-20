//! `cargo xtask maps`: the bundled gazetteer and outlines written from Natural Earth, and the maps
//! fixture (`docs/spikes/maps.md`). The census of map worksheets is a section of
//! `cargo xtask census report`.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::Path;

use anyhow::{Context, Result, bail};
use rfm_geo::gazetteer::fold;
use serde_json::Value;

mod gate;
pub mod us_areas;
pub use gate::gate;

/// Writes the maps fixture (`corpus/maps`, [`rfm_testkit::maps`]) into `out`.
pub fn fixture(out: &Path) -> Result<()> {
    std::fs::create_dir_all(out)?;
    for (name, text) in rfm_testkit::maps::files() {
        std::fs::write(out.join(name), text).with_context(|| format!("writing {name}"))?;
    }
    Ok(())
}

/// Writes the bundled gazetteer into `out` (`crates/geo/data`): `gazetteer.tsv` from the
/// Natural Earth 10m admin-0 and admin-1 GeoJSON files in `natural_earth`
/// (`ne_10m_admin_0_countries.geojson`, `ne_10m_admin_1_states_provinces.geojson`), and, given
/// GeoNames' `cities15000.txt`, `cities.tsv`, each city under its Natural Earth region. Given
/// the US Census Bureau's 2023 national gazetteer files in `us_census`
/// (`2023_Gaz_place_national.txt`, `2023_Gaz_cousubs_national.txt`,
/// `2023_Gaz_zcta_national.txt`, unzipped), `us-places.tsv` and `us-postal.tsv`, and the US
/// cities are left out of `cities.tsv`, so that a US member resolves from public-domain sources
/// only.
pub fn gazetteer(
    natural_earth: &Path,
    geonames: Option<&Path>,
    us_census: Option<&Path>,
    out: &Path,
) -> Result<()> {
    let read = |name: &str| -> Result<Value> {
        let path = natural_earth.join(name);
        let text = std::fs::read_to_string(&path)
            .with_context(|| format!("reading {}", path.display()))?;
        Ok(serde_json::from_str(&text)?)
    };
    let countries = read("ne_10m_admin_0_countries.geojson")?;
    let regions = read("ne_10m_admin_1_states_provinces.geojson")?;
    let mut places: Vec<Place> = Vec::new();
    let mut country_ids: BTreeMap<String, String> = BTreeMap::new();
    // Each country's id by its ISO 3166-1 alpha-2 code, for a city whose region Natural Earth
    // does not hold.
    let mut countries_a2: BTreeMap<String, String> = BTreeMap::new();
    let mut seen_ids = BTreeSet::new();
    for f in features(&countries)? {
        let p = &f["properties"];
        let a3 = text(p, "ADM0_A3").unwrap_or_default();
        let id = country_id(p);
        if !seen_ids.insert(id.clone()) {
            continue;
        }
        country_ids.insert(a3, id.clone());
        for key in ["ISO_A2", "ISO_A2_EH"] {
            if let Some(a2) = text(p, key).filter(|a2| a2.len() == 2) {
                countries_a2.entry(a2).or_insert_with(|| id.clone());
            }
        }
        let primary = [
            "NAME",
            "NAME_LONG",
            "ADMIN",
            "ISO_A2",
            "ISO_A2_EH",
            "ISO_A3",
            "ISO_A3_EH",
            "ADM0_A3",
        ];
        let secondary = [
            "NAME_EN",
            "BRK_NAME",
            "FORMAL_EN",
            "NAME_SORT",
            "NAME_CIAWF",
            "ABBREV",
            "GEOUNIT",
            "SUBUNIT",
        ];
        let names = Names {
            primary: primary.iter().filter_map(|k| text(p, k)).collect(),
            secondary: secondary.iter().filter_map(|k| text(p, k)).collect(),
        };
        places.extend(Place::area("country", &id, "", &f["geometry"], names));
    }
    // GeoNames' first-level code (`US.WA`, `DE.02`) of each region, for the cities.
    let mut by_geonames: BTreeMap<String, String> = BTreeMap::new();
    let mut seen_regions = BTreeSet::new();
    let mut us_states: BTreeMap<String, String> = BTreeMap::new();
    for f in features(&regions)? {
        let p = &f["properties"];
        let Some(parent) = text(p, "adm0_a3").and_then(|a3| country_ids.get(&a3).cloned()) else {
            continue;
        };
        let id = region_id(p);
        if id.is_empty() || !seen_regions.insert(id.clone()) {
            continue;
        }
        if let Some(code) = text(p, "gn_a1_code") {
            by_geonames.entry(code).or_insert_with(|| id.clone());
        }
        if parent == "840"
            && let Some(name) = text(p, "name")
        {
            us_states.insert(name, id.clone());
        }
        let primary = ["name", "postal", "iso_3166_2"];
        let secondary = ["name_en", "gn_name", "woe_name", "code_hasc"];
        let names = Names {
            primary: primary.iter().filter_map(|k| text(p, k)).collect(),
            secondary: secondary
                .iter()
                .filter_map(|k| text(p, k))
                .chain(
                    text(p, "name_alt")
                        .unwrap_or_default()
                        .split('|')
                        .map(str::to_owned),
                )
                .collect(),
        };
        places.extend(Place::area("state", &id, &parent, &f["geometry"], names));
    }
    std::fs::create_dir_all(out)?;
    write_tsv(&out.join("gazetteer.tsv"), &places)?;
    if let Some(geonames) = geonames {
        let text = std::fs::read_to_string(geonames)
            .with_context(|| format!("reading {}", geonames.display()))?;
        let mut cities = Vec::new();
        for line in text.lines() {
            // geonameid, name, asciiname, alternatenames, latitude, longitude, feature class,
            // feature code, country code, cc2, admin1 code, ..., population (14).
            let f: Vec<&str> = line.split('\t').collect();
            let (Some(id), Some(name), Some(ascii), Some(lat), Some(lon)) =
                (f.first(), f.get(1), f.get(2), f.get(4), f.get(5))
            else {
                continue;
            };
            let code = format!(
                "{}.{}",
                f.get(8).copied().unwrap_or_default(),
                f.get(10).copied().unwrap_or_default()
            );
            if us_census.is_some() && f.get(8) == Some(&"US") {
                continue;
            }
            let parent = by_geonames
                .get(&code)
                .or_else(|| countries_a2.get(f.get(8).copied().unwrap_or_default()))
                .cloned()
                .unwrap_or_default();
            let (Ok(latitude), Ok(longitude)) = (lat.parse::<f64>(), lon.parse::<f64>()) else {
                continue;
            };
            let names = Names {
                primary: vec![(*name).to_owned(), (*ascii).to_owned()],
                secondary: Vec::new(),
            };
            let mut place = Place::new("city", id, &parent, latitude, longitude, names);
            place.rank = f.get(14).and_then(|p| p.parse().ok()).unwrap_or(0);
            cities.push(place);
        }
        write_tsv(&out.join("cities.tsv"), &cities)?;
    }
    if let Some(dir) = us_census {
        // Natural Earth's point of a US city (public domain too), by its state and name.
        let mut points: BTreeMap<(String, String), (f64, f64)> = BTreeMap::new();
        for f in features(&read("ne_10m_populated_places_simple.geojson")?)? {
            let p = &f["properties"];
            if text(p, "iso_a2").as_deref() != Some("US") {
                continue;
            }
            let (Some(state), Some(latitude), Some(longitude)) = (
                text(p, "adm1name").and_then(|n| us_states.get(&n).cloned()),
                p["latitude"].as_f64(),
                p["longitude"].as_f64(),
            ) else {
                continue;
            };
            for key in ["name", "nameascii"] {
                if let Some(name) = text(p, key) {
                    points
                        .entry((state.clone(), name.to_lowercase()))
                        .or_insert((latitude, longitude));
                }
            }
        }
        us_places(dir, &seen_regions, &points, out)?;
        us_postal(dir, out)?;
    }
    Ok(())
}

/// Writes `us-gnis.tsv.gz` into `out` (`crates/geo/data`), the second tier of US cities, from
/// the USGS's GNIS `DomesticNames_National.txt`: every feature of class "Populated Place" in a
/// state the bundled gazetteer holds, at its primary point, under the spellings (its name, the
/// name without accents, `St.` and `Saint` either way) that no city of the first tier
/// ([`rfm_geo::gazetteer::Gazetteer::first_tier`]) holds in its state. A place none of whose
/// spellings is left is not written. Places of one name in one state are all written: the name
/// is ambiguous, never the first of them. Gzip'd without a time stamp, so that the same input
/// writes the same bytes.
pub fn gnis(names: &Path, out: &Path) -> Result<()> {
    use rfm_geo::gazetteer::{Gazetteer, match_key};
    use std::io::Write as _;
    let first =
        Gazetteer::first_tier().map_err(|e| anyhow::anyhow!("the bundled gazetteer: {e}"))?;
    let states: BTreeMap<String, String> = first
        .entries()
        .iter()
        .filter(|e| e.level == "state" && e.parent == "840")
        .flat_map(|e| e.spellings.iter().map(|s| (s.clone(), e.id.clone())))
        .collect();
    let text =
        std::fs::read_to_string(names).with_context(|| format!("reading {}", names.display()))?;
    let mut lines = text.lines();
    let header: Vec<&str> = lines
        .next()
        .unwrap_or_default()
        .trim_start_matches('\u{feff}')
        .split('|')
        .collect();
    let column = |name: &str| {
        header
            .iter()
            .position(|h| *h == name)
            .with_context(|| format!("{} has no column {name}", names.display()))
    };
    let (id, name, class, state, latitude, longitude) = (
        column("feature_id")?,
        column("feature_name")?,
        column("feature_class")?,
        column("state_name")?,
        column("prim_lat_dec")?,
        column("prim_long_dec")?,
    );
    let mut places: Vec<(String, u64, String)> = Vec::new();
    let (mut read, mut held) = (0, 0);
    let mut keys: BTreeMap<(String, String), usize> = BTreeMap::new();
    for line in lines {
        let f: Vec<&str> = line.split('|').collect();
        if f.get(class).copied() != Some("Populated Place") {
            continue;
        }
        read += 1;
        let Some(state) = f.get(state).and_then(|s| states.get(&match_key(s))) else {
            continue;
        };
        let (Some(fid), Some(lat), Some(lon)) = (
            f.get(id).and_then(|v| v.trim().parse::<u64>().ok()),
            f.get(latitude).and_then(|v| v.trim().parse::<f64>().ok()),
            f.get(longitude).and_then(|v| v.trim().parse::<f64>().ok()),
        ) else {
            continue;
        };
        let place = f.get(name).map_or("", |n| n.trim());
        if place.is_empty() || (lat == 0.0 && lon == 0.0) {
            continue;
        }
        let mut spellings: BTreeMap<String, String> = BTreeMap::new();
        for s in std::iter::once(place.to_owned())
            .chain(abbreviations(place))
            .flat_map(|s| [fold(&s), s])
        {
            if !s.contains(['|', '\t']) {
                spellings.entry(match_key(&s)).or_insert(s);
            }
        }
        let before = spellings.len();
        spellings.retain(|key, _| {
            !first
                .spelled("city", key)
                .iter()
                .any(|e| e.parent == *state)
        });
        if spellings.len() < before {
            held += 1;
        }
        if spellings.is_empty() {
            continue;
        }
        for key in spellings.keys() {
            *keys.entry((state.clone(), key.clone())).or_default() += 1;
        }
        let spelled: Vec<&str> = spellings.values().map(String::as_str).collect();
        places.push((
            state.clone(),
            fid,
            format!(
                "city\tG{fid}\t{state}\t{lat:.4}\t{lon:.4}\t{}\n",
                spelled.join("|")
            ),
        ));
    }
    places.sort();
    let mut tsv = String::from("level\tid\tparent\tlatitude\tlongitude\tspellings\n");
    for (_, _, line) in &places {
        tsv.push_str(line);
    }
    let path = out.join("us-gnis.tsv.gz");
    let mut gz = flate2::GzBuilder::new()
        .mtime(0)
        .write(Vec::new(), flate2::Compression::best());
    gz.write_all(tsv.as_bytes())?;
    std::fs::write(&path, gz.finish()?).with_context(|| format!("writing {}", path.display()))?;
    eprintln!(
        "{read} populated places; {} written under {} (state, name) keys, {} of them ambiguous; \
         {held} places had a spelling the first tier holds in their state",
        places.len(),
        keys.len(),
        keys.values().filter(|n| **n > 1).count(),
    );
    Ok(())
}

/// The spellings of a name with `St.`, `Ste.`, `Mt.` and `Ft.` written out, and the other way.
fn abbreviations(name: &str) -> Vec<String> {
    let pairs = [
        ("St. ", "Saint "),
        ("Ste. ", "Sainte "),
        ("Mt. ", "Mount "),
        ("Ft. ", "Fort "),
    ];
    let padded = format!("{name} ");
    let mut out = Vec::new();
    for (short, long) in pairs {
        for (from, to) in [(short, long), (long, short)] {
            if padded.contains(from) {
                out.push(padded.replace(from, to).trim().to_owned());
            }
        }
    }
    out
}

/// The rows of a Census gazetteer file, by its header's column names.
fn census_rows(path: &Path) -> Result<Vec<BTreeMap<String, String>>> {
    let text =
        std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    let mut lines = text.lines();
    let header: Vec<String> = lines
        .next()
        .unwrap_or_default()
        .split('\t')
        .map(|h| h.trim().to_owned())
        .collect();
    Ok(lines
        .filter(|l| !l.trim().is_empty())
        .map(|l| {
            header
                .iter()
                .cloned()
                .zip(l.split('\t').map(|v| v.trim().to_owned()))
                .collect()
        })
        .collect())
}

/// The six New England states, where a town (a county subdivision) is the place people name;
/// elsewhere a township with a government ranks below the places of its name.
const NEW_ENGLAND: [&str; 6] = ["CT", "MA", "ME", "NH", "RI", "VT"];

/// `us-places.tsv`: every Census place of a state Natural Earth holds, and every New England
/// town or township with a government, under its state (`US-WA`), at its internal point. A name
/// keeps its legal description off (`Seattle city` is `Seattle`); among places of one name in one
/// state the incorporated one keeps it, then the town, then the larger.
///
/// A Census internal point lies inside the place's area but not always near its centre (a city
/// that is also a county with offshore islands has its point at sea): where Natural Earth holds
/// the city (`points`) and its point is more than 10 km from the Census one, Natural Earth's is
/// taken.
fn us_places(
    dir: &Path,
    regions: &BTreeSet<String>,
    points: &BTreeMap<(String, String), (f64, f64)>,
    out: &Path,
) -> Result<()> {
    let mut places = Vec::new();
    let mut moved = 0;
    let mut read = |file: &str, towns: bool| -> Result<()> {
        for r in census_rows(&dir.join(file))? {
            let (Some(usps), Some(geoid), Some(name)) =
                (r.get("USPS"), r.get("GEOID"), r.get("NAME"))
            else {
                continue;
            };
            let parent = format!("US-{usps}");
            if !regions.contains(&parent) {
                continue;
            }
            let funcstat = r.get("FUNCSTAT").map_or("", String::as_str);
            if towns && funcstat != "A" {
                continue;
            }
            let (Some(mut latitude), Some(mut longitude)) = (
                r.get("INTPTLAT").and_then(|v| v.parse::<f64>().ok()),
                r.get("INTPTLONG").and_then(|v| v.parse::<f64>().ok()),
            ) else {
                continue;
            };
            let land: u64 = r.get("ALAND").and_then(|v| v.parse().ok()).unwrap_or(0);
            let (primary, secondary) = place_names(name);
            if primary.is_empty() {
                continue;
            }
            if !towns
                && let Some(&(lat, lon)) = points.get(&(parent.clone(), primary.to_lowercase()))
                && rfm_validate::gates::g1::geo::distance_km((latitude, longitude), (lat, lon))
                    > 10.0
            {
                (latitude, longitude) = (lat, lon);
                moved += 1;
            }
            let id = format!("{}{geoid}", if towns { 'T' } else { 'P' });
            let mut place = Place::new(
                "city",
                &id,
                &parent,
                latitude,
                longitude,
                Names {
                    primary: vec![primary],
                    secondary,
                },
            );
            const BAND: u64 = 1_000_000_000_000;
            let new_england = NEW_ENGLAND.contains(&usps.as_str());
            place.rank = land
                + match (towns, funcstat) {
                    (false, "A" | "F" | "B" | "C") => 3 * BAND,
                    (true, _) if new_england => 2 * BAND,
                    (true, _) => BAND,
                    _ => 0,
                };
            places.push(place);
        }
        Ok(())
    };
    read("2023_Gaz_place_national.txt", false)?;
    read("2023_Gaz_cousubs_national.txt", true)?;
    eprintln!("{moved} US places at Natural Earth's point");
    write_tsv(&out.join("us-places.tsv"), &places)
}

/// A Census place's name without its legal description, and other spellings people use:
/// `St.` and `Saint` either way, a consolidated city by its first name (`Nashville-Davidson
/// metropolitan government (balance)` is also `Nashville`), `Urban Honolulu` as `Honolulu`.
fn place_names(name: &str) -> (String, Vec<String>) {
    let mut words: Vec<&str> = name.split_whitespace().collect();
    let consolidated = name.contains("(balance)")
        || name.contains("government")
        || (name.contains('-') && name.ends_with(" County"));
    while words.len() > 1
        && words.last().is_some_and(|w| {
            *w == "CDP" || *w == "(balance)" || w.starts_with(|c: char| c.is_lowercase())
        })
    {
        words.pop();
    }
    let primary = words.join(" ");
    let mut secondary = Vec::new();
    if consolidated && let Some(first) = primary.split(['-', '/', ',']).next() {
        secondary.push(first.trim().to_owned());
    }
    if let Some(rest) = primary.strip_prefix("Urban ") {
        secondary.push(rest.to_owned());
    }
    // `Boise City city` is `Boise` too, `Franklin Town city` is `Franklin`, `City of Orange
    // township` is `Orange`.
    for suffix in [" City", " Town", " Village"] {
        if let Some(rest) = primary.strip_suffix(suffix) {
            secondary.push(rest.to_owned());
        }
    }
    for prefix in ["City of ", "Town of ", "Village of ", "Borough of "] {
        if let Some(rest) = primary.strip_prefix(prefix) {
            secondary.push(rest.to_owned());
        }
    }
    let pairs = [
        ("St. ", "Saint "),
        ("Ste. ", "Sainte "),
        ("Mt. ", "Mount "),
        ("Ft. ", "Fort "),
    ];
    for s in std::iter::once(primary.clone()).chain(secondary.clone()) {
        let padded = format!("{s} ");
        for (short, long) in pairs {
            for (from, to) in [(short, long), (long, short)] {
                if padded.contains(from) {
                    secondary.push(padded.replace(from, to).trim().to_owned());
                }
            }
        }
    }
    secondary.retain(|s| *s != primary && !s.is_empty());
    (primary, secondary)
}

/// `us-postal.tsv`: every ZIP Code Tabulation Area at its internal point, spelled with its five
/// digits and, for a code with leading zeros, without them (a postal code read as a number).
fn us_postal(dir: &Path, out: &Path) -> Result<()> {
    let mut places = Vec::new();
    for r in census_rows(&dir.join("2023_Gaz_zcta_national.txt"))? {
        let Some(code) = r.get("GEOID") else { continue };
        let (Some(latitude), Some(longitude)) = (
            r.get("INTPTLAT").and_then(|v| v.parse::<f64>().ok()),
            r.get("INTPTLONG").and_then(|v| v.parse::<f64>().ok()),
        ) else {
            continue;
        };
        let short = code.trim_start_matches('0');
        let secondary = if short.len() < code.len() && !short.is_empty() {
            vec![short.to_owned()]
        } else {
            Vec::new()
        };
        places.push(Place::new(
            "postal",
            code,
            "",
            latitude,
            longitude,
            Names {
                primary: vec![code.clone()],
                secondary,
            },
        ));
    }
    write_tsv(&out.join("us-postal.tsv"), &places)
}

/// The gazetteer id of a Natural Earth admin-0 feature: its ISO 3166-1 numeric code, else its
/// Natural Earth code.
fn country_id(p: &Value) -> String {
    text(p, "ISO_N3")
        .or_else(|| text(p, "ISO_N3_EH"))
        .or_else(|| text(p, "ADM0_A3"))
        .unwrap_or_default()
}

/// The gazetteer id of a Natural Earth admin-1 feature: its ISO 3166-2 code, else its Natural
/// Earth code.
fn region_id(p: &Value) -> String {
    text(p, "iso_3166_2")
        .filter(|c| c.len() > 3 && !c.ends_with('~'))
        .or_else(|| text(p, "adm1_code"))
        .unwrap_or_default()
}

/// Writes the outlines the app draws for filled maps into `out` (`packages/kit/geo`), from the
/// same Natural Earth 10m files as the gazetteer and keyed by the gazetteer's ids:
/// `countries.json`, one `regions/<country id>.json` per country with first-level regions, and
/// `index.json` listing them. Each is a GeoJSON feature collection; a feature's `keys` are the
/// gazetteer's spellings of the area as match keys, for an app that has the member but not the
/// area id (a fixture from Tableau's summary data, which holds no geometry).
pub fn shapes(natural_earth: &Path, out: &Path) -> Result<()> {
    let read = |name: &str| -> Result<Value> {
        let path = natural_earth.join(name);
        let text = std::fs::read_to_string(&path)
            .with_context(|| format!("reading {}", path.display()))?;
        Ok(serde_json::from_str(&text)?)
    };
    let gazetteer = rfm_geo::gazetteer::Gazetteer::bundled()
        .map_err(|e| anyhow::anyhow!("the bundled gazetteer: {e:?}"))?;
    let mut keys: BTreeMap<(&str, &str), Vec<&str>> = BTreeMap::new();
    for e in gazetteer.entries() {
        keys.entry((e.level.as_str(), e.id.as_str()))
            .or_default()
            .extend(e.spellings.iter().map(String::as_str));
    }
    let countries = read("ne_10m_admin_0_countries.geojson")?;
    let regions = read("ne_10m_admin_1_states_provinces.geojson")?;
    std::fs::create_dir_all(out.join("regions"))?;

    // Neighbours are simplified together (the countries of the world, the regions of each
    // country), so that their outlines meet on the same vertices.
    let together = |sources: Vec<Source>, level: &str, tolerance: f64, digits: i32| -> Vec<Value> {
        let polygons: Vec<Vec<rfm_geo::shapes::Polygon>> =
            sources.iter().map(|s| s.polygons.clone()).collect();
        rfm_geo::shapes::simplify_shared(&polygons, tolerance, digits)
            .into_iter()
            .zip(&sources)
            .filter_map(|(simplified, s)| {
                shape(
                    simplified,
                    &s.id,
                    &s.name,
                    keys.get(&(level, s.id.as_str())),
                )
            })
            .collect()
    };
    let mut country_ids: BTreeMap<String, String> = BTreeMap::new();
    let mut country_names: BTreeMap<String, String> = BTreeMap::new();
    let mut world_sources = Vec::new();
    for f in features(&countries)? {
        let p = &f["properties"];
        let id = country_id(p);
        if id.is_empty() || country_names.contains_key(&id) {
            continue;
        }
        country_ids.insert(text(p, "ADM0_A3").unwrap_or_default(), id.clone());
        let name = text(p, "NAME").unwrap_or_default();
        country_names.insert(id.clone(), name.clone());
        let Some(polygons) = polygons(&f["geometry"]) else {
            continue;
        };
        world_sources.push(Source { id, name, polygons });
    }
    let world = together(world_sources, "country", COUNTRY_TOLERANCE, 2);
    let mut sources_by_country: BTreeMap<String, Vec<Source>> = BTreeMap::new();
    let mut seen = BTreeSet::new();
    for f in features(&regions)? {
        let p = &f["properties"];
        let Some(parent) = text(p, "adm0_a3").and_then(|a3| country_ids.get(&a3).cloned()) else {
            continue;
        };
        let id = region_id(p);
        if id.is_empty() || !seen.insert(id.clone()) {
            continue;
        }
        let name = text(p, "name").unwrap_or_default();
        let Some(polygons) = polygons(&f["geometry"]) else {
            continue;
        };
        sources_by_country
            .entry(parent)
            .or_default()
            .push(Source { id, name, polygons });
    }
    let by_country: BTreeMap<String, Vec<Value>> = sources_by_country
        .into_iter()
        .map(|(country, sources)| (country, together(sources, "state", REGION_TOLERANCE, 3)))
        .filter(|(_, features)| !features.is_empty())
        .collect();

    let collection = |features: Vec<Value>| serde_json::json!({ "type": "FeatureCollection", "features": features });
    let mut files = serde_json::Map::new();
    let write = |file: &str, value: &Value| -> Result<u64> {
        let path = out.join(file);
        let text = serde_json::to_string(value)?;
        std::fs::write(&path, &text).with_context(|| format!("writing {}", path.display()))?;
        Ok(text.len() as u64)
    };
    let bytes = write("countries.json", &collection(world.clone()))?;
    files.insert(
        "countries".to_owned(),
        serde_json::json!({ "level": "country", "features": world.len(), "bytes": bytes }),
    );
    for (country, features) in by_country {
        let count = features.len();
        let file = format!("regions/{country}");
        let bytes = write(&format!("{file}.json"), &collection(features))?;
        files.insert(
            file,
            serde_json::json!({
                "level": "state",
                "country": country,
                "name": country_names.get(&country),
                "features": count,
                "bytes": bytes,
            }),
        );
    }
    let mut index = serde_json::json!({
        "source": "Natural Earth 1:10m Cultural Vectors (admin 0 countries, admin 1 states and provinces), simplified",
        "licence": "Public domain",
        "licenceFile": "LICENSE-natural-earth.md",
        "tolerance": { "country": COUNTRY_TOLERANCE, "state": REGION_TOLERANCE },
        "files": files,
    });
    // The US counties' and metro areas' entries (`maps us-areas`) are kept.
    if let Ok(old) = std::fs::read_to_string(out.join("index.json")) {
        let old: Value = serde_json::from_str(&old)?;
        for (file, entry) in old["files"].as_object().into_iter().flatten() {
            if file.starts_with("counties/") || file.starts_with("metros/") {
                index["files"][file] = entry.clone();
            }
        }
        for level in ["county", "cbsa"] {
            if !old["tolerance"][level].is_null() {
                index["tolerance"][level] = old["tolerance"][level].clone();
            }
        }
    }
    std::fs::write(
        out.join("index.json"),
        serde_json::to_string_pretty(&index)? + "\n",
    )?;
    borders(natural_earth, out)?;
    eprintln!("wrote {}", out.display());
    Ok(())
}

/// Writes the border lines a map's basemap draws (`borders.json`) into `out` and lists the file
/// in `out/index.json`, from the same Natural Earth 10m files as the outlines: the edges two
/// countries share (`level: country`) and, within each country, the edges two of its first-level
/// regions share (`level: state`, with the country's id). Coasts are no border, so that a basemap
/// strokes borders without outlining the land. One MultiLineString feature per level and country.
pub fn borders(natural_earth: &Path, out: &Path) -> Result<()> {
    let read = |name: &str| -> Result<Value> {
        let path = natural_earth.join(name);
        let text = std::fs::read_to_string(&path)
            .with_context(|| format!("reading {}", path.display()))?;
        Ok(serde_json::from_str(&text)?)
    };
    let countries = read("ne_10m_admin_0_countries.geojson")?;
    let regions = read("ne_10m_admin_1_states_provinces.geojson")?;
    let mut country_ids: BTreeMap<String, String> = BTreeMap::new();
    let mut world = Vec::new();
    for f in features(&countries)? {
        let p = &f["properties"];
        let id = country_id(p);
        if id.is_empty() || country_ids.values().any(|v| v == &id) {
            continue;
        }
        country_ids.insert(text(p, "ADM0_A3").unwrap_or_default(), id);
        world.push(polygons(&f["geometry"]).unwrap_or_default());
    }
    let mut by_country: BTreeMap<String, Vec<Vec<rfm_geo::shapes::Polygon>>> = BTreeMap::new();
    let mut seen = BTreeSet::new();
    for f in features(&regions)? {
        let p = &f["properties"];
        let Some(parent) = text(p, "adm0_a3").and_then(|a3| country_ids.get(&a3).cloned()) else {
            continue;
        };
        let id = region_id(p);
        if id.is_empty() || !seen.insert(id) {
            continue;
        }
        by_country
            .entry(parent)
            .or_default()
            .push(polygons(&f["geometry"]).unwrap_or_default());
    }
    let lines = |features: &[Vec<rfm_geo::shapes::Polygon>], tolerance: f64, digits: i32| {
        rfm_geo::shapes::shared_edges(features)
            .iter()
            .filter_map(|l| rfm_geo::shapes::simplify_line(l, tolerance, digits))
            .map(|l| l.into_iter().map(|(x, y)| [x, y]).collect::<Vec<_>>())
            .collect::<Vec<_>>()
    };
    let feature = |properties: Value, coordinates: Vec<Vec<[f64; 2]>>| {
        serde_json::json!({
            "type": "FeatureCollection",
            "features": [{
                "type": "Feature",
                "properties": properties,
                "geometry": { "type": "MultiLineString", "coordinates": coordinates },
            }],
        })
    };
    let index_path = out.join("index.json");
    let mut index: Value = serde_json::from_str(
        &std::fs::read_to_string(&index_path)
            .with_context(|| format!("reading {}", index_path.display()))?,
    )?;
    let mut write = |file: String, value: &Value, extra: Value| -> Result<()> {
        let path = out.join(format!("{file}.json"));
        let text = serde_json::to_string(value)?;
        std::fs::write(&path, &text).with_context(|| format!("writing {}", path.display()))?;
        let mut entry = serde_json::json!({ "level": "border", "bytes": text.len() });
        if let (Some(entry), Some(extra)) = (entry.as_object_mut(), extra.as_object()) {
            entry.extend(extra.clone());
        }
        index["files"][file] = entry;
        Ok(())
    };
    let country_lines = lines(&world, BORDER_TOLERANCE.0, 2);
    let count = country_lines.len();
    write(
        "borders".to_owned(),
        &feature(serde_json::json!({ "level": "country" }), country_lines),
        serde_json::json!({ "lines": count }),
    )?;
    std::fs::create_dir_all(out.join("borders"))?;
    for (country, regions) in &by_country {
        // Every country with regions has its file, as it has their outlines, so that the
        // assembler can name it from the gazetteer alone; an island state's may hold no line.
        let coordinates = lines(regions, BORDER_TOLERANCE.1, 3);
        let count = coordinates.len();
        write(
            format!("borders/{country}"),
            &feature(
                serde_json::json!({ "level": "state", "country": country }),
                coordinates,
            ),
            serde_json::json!({ "country": country, "lines": count }),
        )?;
    }
    index["tolerance"]["border"] =
        serde_json::json!({ "country": BORDER_TOLERANCE.0, "state": BORDER_TOLERANCE.1 });
    std::fs::write(&index_path, serde_json::to_string_pretty(&index)? + "\n")?;
    eprintln!("wrote the borders into {}", out.display());
    Ok(())
}

/// Douglas–Peucker tolerance of the border lines, in degrees: between countries (as the country
/// outlines, finer), and between the regions of one country (as the region outlines).
const BORDER_TOLERANCE: (f64, f64) = (0.05, REGION_TOLERANCE);

/// Douglas–Peucker tolerance of the countries' outlines, in degrees (about 10 km).
const COUNTRY_TOLERANCE: f64 = 0.1;
/// Douglas–Peucker tolerance of the regions' outlines, in degrees (about 3 km).
const REGION_TOLERANCE: f64 = 0.03;

/// A GeoJSON Polygon or MultiPolygon as polygons of rings; `None` for any other geometry.
fn polygons(geometry: &Value) -> Option<Vec<rfm_geo::shapes::Polygon>> {
    let parts: Vec<&Value> = match geometry["type"].as_str()? {
        "Polygon" => vec![&geometry["coordinates"]],
        "MultiPolygon" => geometry["coordinates"].as_array()?.iter().collect(),
        _ => return None,
    };
    Some(
        parts
            .iter()
            .filter_map(|polygon| {
                polygon.as_array().map(|rings| {
                    rings
                        .iter()
                        .filter_map(|ring| {
                            ring.as_array().map(|points| {
                                points
                                    .iter()
                                    .filter_map(|p| Some((p[0].as_f64()?, p[1].as_f64()?)))
                                    .collect()
                            })
                        })
                        .collect()
                })
            })
            .collect(),
    )
}

/// An area as Natural Earth draws it, before simplification.
struct Source {
    id: String,
    name: String,
    polygons: Vec<rfm_geo::shapes::Polygon>,
}

/// One simplified feature: `id`, its name and match keys, a MultiPolygon.
fn shape(
    simplified: Vec<rfm_geo::shapes::Polygon>,
    id: &str,
    name: &str,
    keys: Option<&Vec<&str>>,
) -> Option<Value> {
    if simplified.is_empty() {
        return None;
    }
    let coordinates: Vec<Vec<Vec<[f64; 2]>>> = simplified
        .into_iter()
        .map(|polygon| {
            polygon
                .into_iter()
                .map(|ring| ring.into_iter().map(|(x, y)| [x, y]).collect())
                .collect()
        })
        .collect();
    let mut keys: Vec<&str> = keys.cloned().unwrap_or_default();
    keys.sort_unstable();
    keys.dedup();
    Some(serde_json::json!({
        "type": "Feature",
        "id": id,
        "properties": { "name": name, "keys": keys },
        "geometry": { "type": "MultiPolygon", "coordinates": coordinates },
    }))
}

/// Writes places as the gazetteer's file. A secondary spelling (an alternative or a
/// historical name) that is a sibling's primary spelling is dropped: `Washington` names the
/// state, not the district whose English name it is, as Tableau places it. A spelling several
/// siblings share is kept by the most populous only (the larger of two cities of one name in
/// one region), so that it resolves, as Tableau resolves it.
fn write_tsv(path: &Path, places: &[Place]) -> Result<()> {
    let mut primaries: BTreeMap<(&str, &str), BTreeSet<String>> = BTreeMap::new();
    let mut owner: BTreeMap<(&str, &str, String), (u64, &str)> = BTreeMap::new();
    // A secondary spelling several ranked siblings share goes to the highest ranked of them.
    let mut secondary_owner: BTreeMap<(&str, &str, String), (u64, &str)> = BTreeMap::new();
    for place in places.iter().filter(|p| p.rank > 0) {
        for s in &place.secondary {
            let claim = (place.rank, place.id.as_str());
            secondary_owner
                .entry((place.level, place.parent.as_str(), s.to_lowercase()))
                .and_modify(|o| {
                    if claim.0 > o.0 {
                        *o = claim;
                    }
                })
                .or_insert(claim);
        }
    }
    for place in places {
        primaries
            .entry((place.level, place.parent.as_str()))
            .or_default()
            .extend(place.primary.iter().map(|s| s.to_lowercase()));
        for s in &place.primary {
            let key = (place.level, place.parent.as_str(), s.to_lowercase());
            let claim = (place.rank, place.id.as_str());
            owner
                .entry(key)
                .and_modify(|o| {
                    if claim.0 > o.0 {
                        *o = claim;
                    }
                })
                .or_insert(claim);
        }
    }
    let mut lines: Vec<String> = Vec::new();
    for place in places {
        let siblings = &primaries[&(place.level, place.parent.as_str())];
        let mut spellings: BTreeSet<&str> = place
            .primary
            .iter()
            .filter(|s| {
                place.rank == 0
                    || owner
                        .get(&(place.level, place.parent.as_str(), s.to_lowercase()))
                        .is_none_or(|o| o.1 == place.id)
            })
            .map(String::as_str)
            .collect();
        spellings.extend(
            place
                .secondary
                .iter()
                .filter(|s| !siblings.contains(&s.to_lowercase()))
                .filter(|s| {
                    place.rank == 0
                        || secondary_owner
                            .get(&(place.level, place.parent.as_str(), s.to_lowercase()))
                            .is_none_or(|o| o.1 == place.id)
                })
                .map(String::as_str),
        );
        if spellings.is_empty() {
            continue;
        }
        let spellings: Vec<&str> = spellings.into_iter().collect();
        lines.push(format!(
            "{}\t{}\t{}\t{:.4}\t{:.4}\t{}",
            place.level,
            place.id,
            place.parent,
            place.latitude,
            place.longitude,
            spellings.join("|")
        ));
    }
    lines.sort();
    let mut s = String::from("level\tid\tparent\tlatitude\tlongitude\tspellings\n");
    for l in lines {
        let _ = writeln!(s, "{l}");
    }
    std::fs::write(path, s)?;
    eprintln!("wrote {}", path.display());
    Ok(())
}

/// The names of a place, before they become spellings.
struct Names {
    primary: Vec<String>,
    secondary: Vec<String>,
}

/// A place read from Natural Earth or GeoNames, before its spellings are checked against its
/// siblings'.
struct Place {
    level: &'static str,
    id: String,
    parent: String,
    latitude: f64,
    longitude: f64,
    /// The population, for a city; 0 for an area.
    rank: u64,
    primary: BTreeSet<String>,
    secondary: BTreeSet<String>,
}

impl Place {
    fn new(
        level: &'static str,
        id: &str,
        parent: &str,
        latitude: f64,
        longitude: f64,
        names: Names,
    ) -> Self {
        let primary = spellings(names.primary.into_iter());
        let mut secondary = spellings(names.secondary.into_iter());
        secondary.retain(|s| !primary.contains(s));
        Self {
            level,
            id: id.to_owned(),
            parent: parent.to_owned(),
            latitude,
            longitude,
            rank: 0,
            primary,
            secondary,
        }
    }

    fn area(
        level: &'static str,
        id: &str,
        parent: &str,
        geometry: &Value,
        names: Names,
    ) -> Option<Self> {
        let (latitude, longitude) = centroid(geometry)?;
        Some(Self::new(level, id, parent, latitude, longitude, names))
    }
}

/// The spellings, trimmed, each also with its accents folded.
fn spellings(values: impl Iterator<Item = String>) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for s in values {
        let s = s.trim();
        if !s.is_empty() && !s.contains(['\t', '|']) {
            out.insert(s.to_owned());
            out.insert(fold(s));
        }
    }
    out
}
fn features(collection: &Value) -> Result<&Vec<Value>> {
    match collection["features"].as_array() {
        Some(f) => Ok(f),
        None => bail!("not a feature collection"),
    }
}

/// A property as text, `None` when absent, empty or Natural Earth's `-99`.
fn text(p: &Value, key: &str) -> Option<String> {
    let v = match &p[key] {
        Value::String(s) => s.trim().to_owned(),
        Value::Number(n) => n.to_string(),
        _ => return None,
    };
    (!v.is_empty() && v != "-99" && v != "-1").then_some(v)
}

/// The area centroid of the largest polygon's outer ring, as (latitude, longitude), computed in
/// degrees on the plane (the parts are small enough for that).
fn centroid(geometry: &Value) -> Option<(f64, f64)> {
    let polygons: Vec<&Value> = match geometry["type"].as_str()? {
        "Polygon" => vec![&geometry["coordinates"]],
        "MultiPolygon" => geometry["coordinates"].as_array()?.iter().collect(),
        _ => return None,
    };
    let mut best: Option<(f64, f64, f64)> = None;
    for polygon in polygons {
        let ring = polygon.as_array()?.first()?.as_array()?;
        let points: Vec<(f64, f64)> = ring
            .iter()
            .filter_map(|p| Some((p[0].as_f64()?, p[1].as_f64()?)))
            .collect();
        let (mut a, mut cx, mut cy) = (0.0, 0.0, 0.0);
        for w in points.windows(2) {
            let ((x0, y0), (x1, y1)) = (w[0], w[1]);
            let cross = x0 * y1 - x1 * y0;
            a += cross;
            cx += (x0 + x1) * cross;
            cy += (y0 + y1) * cross;
        }
        if a.abs() < 1e-12 {
            continue;
        }
        let (x, y) = (cx / (3.0 * a), cy / (3.0 * a));
        if best.is_none_or(|(area, _, _)| a.abs() > area) {
            best = Some((a.abs(), x, y));
        }
    }
    best.map(|(_, x, y)| (y, x))
}
