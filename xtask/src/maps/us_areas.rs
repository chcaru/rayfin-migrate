//! The US counties and core-based statistical areas (`docs/spikes/maps.md`, "Counties and metro
//! areas"): their places for the gazetteer (`crates/geo/data/us-counties.tsv`, `us-cbsa.tsv`)
//! and their outlines for the kit (`packages/kit/geo/counties/840.json`, `metros/840.json`),
//! from the US Census Bureau's 2023 gazetteer files and cartographic boundary files, with the
//! 2018 CBSA files for the areas Tableau places by the 2013 delineation (public domain,
//! `LICENSE-us-census.md`).

use std::collections::{BTreeMap, BTreeSet};
use std::io::Read as _;
use std::path::Path;

use anyhow::{Context, Result, bail};
use rfm_geo::shapes::{Polygon, Ring};
use serde_json::Value;

use super::{Names, Place, census_rows, shape, write_tsv};

/// One shapefile record's attributes, by column name.
type Attributes = BTreeMap<String, String>;

/// Douglas–Peucker tolerance of the county and CBSA outlines, in degrees (about 1 km): the
/// largest at which no county of the 1:20,000,000 file vanishes or loses its shape.
pub const TOLERANCE: f64 = 0.01;

/// Decimals the outlines' coordinates are rounded to.
const DIGITS: i32 = 3;

/// The prefix of a county's gazetteer id and area id: the part before the `-` names the outline
/// file an app loads ([`COUNTIES_FILE`]).
pub const COUNTY_PREFIX: &str = "USC";

/// The prefix of a core-based statistical area's gazetteer id and area id ([`METROS_FILE`]).
pub const CBSA_PREFIX: &str = "USM";

/// The kit's file of county outlines, under `packages/kit/geo`, without `.json`.
pub const COUNTIES_FILE: &str = "counties/840";

/// The kit's file of CBSA outlines, under `packages/kit/geo`, without `.json`.
pub const METROS_FILE: &str = "metros/840";

/// Writes `us-counties.tsv` and `us-cbsa.tsv` into `gazetteer_out` and the two outline files
/// into `shapes_out`, listing them in its `index.json` (written by `maps shapes` and `maps
/// borders`, so this runs after them). `dir` holds the Census Bureau's
/// `2023_Gaz_counties_national.txt`, `2023_Gaz_cbsa_national.txt`, `2018_Gaz_cbsa_national.txt`
/// (unzipped), `cb_2023_us_county_20m.zip`, `cb_2023_us_cbsa_20m.zip` and
/// `cb_2018_us_cbsa_20m.zip`. Fails when an area of the boundary
/// file has no gazetteer entry or the simplified outlines hold fewer areas than the source.
pub fn us_areas(dir: &Path, gazetteer_out: &Path, shapes_out: &Path) -> Result<()> {
    let regions = rfm_geo::gazetteer::Gazetteer::regions()
        .context("the bundled gazetteer's regions are malformed")?;
    let us_states: BTreeSet<&str> = regions
        .entries()
        .iter()
        .filter(|e| e.level == "state" && e.id.starts_with("US-"))
        .map(|e| e.id.as_str())
        .collect();

    let mut counties = Vec::new();
    for r in census_rows(&dir.join("2023_Gaz_counties_national.txt"))? {
        let (Some(usps), Some(geoid), Some(name)) = (r.get("USPS"), r.get("GEOID"), r.get("NAME"))
        else {
            continue;
        };
        let state = format!("US-{usps}");
        let parent = if us_states.contains(state.as_str()) {
            state
        } else {
            String::new()
        };
        let Some((latitude, longitude)) = point(&r) else {
            continue;
        };
        counties.push(Place::new(
            "county",
            &format!("{COUNTY_PREFIX}-{geoid}"),
            &parent,
            latitude,
            longitude,
            county_names(name, geoid),
        ));
    }
    // Tableau's CBSA/MSA role lists the current codes, but places each by the February 2013
    // delineation (as the 2014 to 2018 files draw it): an area whose code both lists hold takes
    // its point, outline and former name from 2018 (`docs/spikes/maps.md`).
    let earlier: BTreeMap<String, BTreeMap<String, String>> =
        census_rows(&dir.join("2018_Gaz_cbsa_national.txt"))?
            .into_iter()
            .filter_map(|r| Some((r.get("GEOID")?.clone(), r)))
            .collect();
    let mut metros = Vec::new();
    for r in census_rows(&dir.join("2023_Gaz_cbsa_national.txt"))? {
        let (Some(geoid), Some(name)) = (r.get("GEOID"), r.get("NAME")) else {
            continue;
        };
        let before = earlier.get(geoid);
        let Some((latitude, longitude)) = before.and_then(point).or_else(|| point(&r)) else {
            continue;
        };
        let mut names = cbsa_names(name, geoid);
        if let Some(former) = before.and_then(|b| b.get("NAME")).filter(|f| *f != name) {
            let former = cbsa_names(former, geoid);
            names.secondary.extend(
                former
                    .primary
                    .into_iter()
                    .chain(former.secondary)
                    .filter(|n| !names.primary.contains(n)),
            );
        }
        metros.push(Place::new(
            "cbsa",
            &format!("{CBSA_PREFIX}-{geoid}"),
            "",
            latitude,
            longitude,
            names,
        ));
    }
    write_tsv(&gazetteer_out.join("us-counties.tsv"), &counties)?;
    write_tsv(&gazetteer_out.join("us-cbsa.tsv"), &metros)?;

    let index_path = shapes_out.join("index.json");
    let mut index: Value = serde_json::from_str(
        &std::fs::read_to_string(&index_path)
            .with_context(|| format!("reading {}", index_path.display()))?,
    )?;
    for (file, level, prefix, tsv, boundary, name_field) in [
        (
            COUNTIES_FILE,
            "county",
            COUNTY_PREFIX,
            "us-counties.tsv",
            "cb_2023_us_county_20m",
            "NAMELSAD",
        ),
        (
            METROS_FILE,
            "cbsa",
            CBSA_PREFIX,
            "us-cbsa.tsv",
            "cb_2023_us_cbsa_20m",
            "NAME",
        ),
    ] {
        // The match keys the gazetteer file holds, so that an outline joins a member the
        // gazetteer resolves (as `maps shapes` keys the Natural Earth outlines).
        let written = rfm_geo::gazetteer::Gazetteer::parse(&std::fs::read_to_string(
            gazetteer_out.join(tsv),
        )?)
        .map_err(|e| anyhow::anyhow!("{tsv}: {e:?}"))?;
        let keys: BTreeMap<&str, Vec<&str>> = written
            .entries()
            .iter()
            .map(|e| {
                (
                    e.id.as_str(),
                    e.spellings.iter().map(String::as_str).collect(),
                )
            })
            .collect();
        let (shapes, rows) = if level == "cbsa" {
            // The 2023 list of areas, each drawn as 2018 drew it where 2018 holds it.
            let (old_shapes, old_rows) =
                read_shapefile(&dir.join("cb_2018_us_cbsa_20m.zip"), "cb_2018_us_cbsa_20m")?;
            let old: BTreeMap<String, Vec<Polygon>> = old_rows
                .iter()
                .filter_map(|r| r.get("GEOID").cloned())
                .zip(old_shapes)
                .collect();
            let (shapes, rows) = read_shapefile(&dir.join(format!("{boundary}.zip")), boundary)?;
            let shapes = shapes
                .into_iter()
                .zip(&rows)
                .map(|(s, r)| {
                    r.get("GEOID")
                        .and_then(|g| old.get(g))
                        .cloned()
                        .unwrap_or(s)
                })
                .collect();
            (shapes, rows)
        } else {
            read_shapefile(&dir.join(format!("{boundary}.zip")), boundary)?
        };
        let mut ids = Vec::new();
        let mut names = Vec::new();
        for row in &rows {
            let geoid = row.get("GEOID").cloned().unwrap_or_default();
            let id = format!("{prefix}-{geoid}");
            if !keys.contains_key(id.as_str()) {
                bail!("{boundary}: area {geoid} has no entry in the gazetteer file");
            }
            ids.push(id);
            names.push(row.get(name_field).cloned().unwrap_or_default());
        }
        let simplified = rfm_geo::shapes::simplify_shared(&shapes, TOLERANCE, DIGITS);
        let features: Vec<Value> = simplified
            .into_iter()
            .zip(ids.iter().zip(&names))
            .filter_map(|(polygons, (id, name))| shape(polygons, id, name, keys.get(id.as_str())))
            .collect();
        if features.len() != rows.len() {
            bail!(
                "{boundary}: {} of {} areas are left after simplification at {TOLERANCE}",
                features.len(),
                rows.len()
            );
        }
        let text = serde_json::to_string(
            &serde_json::json!({ "type": "FeatureCollection", "features": features }),
        )?;
        let path = shapes_out.join(format!("{file}.json"));
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&path, &text).with_context(|| format!("writing {}", path.display()))?;
        let source = if level == "cbsa" {
            format!(
                "US Census Bureau, {boundary} (2023 cartographic boundary file, 1:20,000,000) for \
                 the list of areas, each drawn from cb_2018_us_cbsa_20m where that file holds \
                 it, simplified"
            )
        } else {
            format!(
                "US Census Bureau, {boundary} (2023 cartographic boundary file, 1:20,000,000), \
                 simplified"
            )
        };
        index["files"][file] = serde_json::json!({
            "level": level,
            "country": "840",
            "features": features.len(),
            "sourceFeatures": rows.len(),
            "bytes": text.len(),
            "source": source,
            "licenceFile": "LICENSE-us-census.md",
        });
        index["tolerance"][level] = serde_json::json!(TOLERANCE);
        eprintln!("wrote {} ({} areas)", path.display(), features.len());
    }
    std::fs::write(&index_path, serde_json::to_string_pretty(&index)? + "\n")?;
    Ok(())
}

/// A gazetteer row's internal point, as (latitude, longitude).
fn point(r: &BTreeMap<String, String>) -> Option<(f64, f64)> {
    Some((
        r.get("INTPTLAT")?.parse().ok()?,
        r.get("INTPTLONG")?.parse().ok()?,
    ))
}

/// The legal descriptions a county's name ends with, longest first.
const COUNTY_KINDS: [&str; 9] = [
    " City and Borough",
    " Census Area",
    " Planning Region",
    " Municipality",
    " Municipio",
    " Borough",
    " County",
    " Parish",
    " city",
];

/// A county's spellings: its name as the Census Bureau writes it (`Autauga County`), the name
/// without its legal description (`Autauga`), and its five-digit code (`01001`); as secondary
/// spellings, the code without leading zeros (a code read as a number) and `St.` and `Saint`
/// either way. An independent city's short name (`Richmond` for `Richmond city`) is secondary,
/// so that a county of the same name in its state keeps it.
fn county_names(name: &str, geoid: &str) -> Names {
    let mut primary = vec![name.to_owned(), geoid.to_owned()];
    let mut secondary = Vec::new();
    if let Some((short, kind)) = COUNTY_KINDS
        .iter()
        .find_map(|k| name.strip_suffix(k).map(|s| (s, *k)))
    {
        if kind == " city" {
            secondary.push(short.to_owned());
        } else {
            primary.push(short.to_owned());
        }
    }
    let short = geoid.trim_start_matches('0');
    if short.len() < geoid.len() && !short.is_empty() {
        secondary.push(short.to_owned());
    }
    for n in primary.clone().iter().chain(secondary.clone().iter()) {
        secondary.extend(super::abbreviations(n));
    }
    Names { primary, secondary }
}

/// A core-based statistical area's spellings: its name as the Census Bureau writes it
/// (`Abilene, TX Metro Area`), the name without its kind (`Abilene, TX`), and its code
/// (`10180`), which is how Tableau's CBSA/MSA role is most often fed.
fn cbsa_names(name: &str, geoid: &str) -> Names {
    let mut primary = vec![name.to_owned(), geoid.to_owned()];
    for kind in [" Metro Area", " Micro Area"] {
        if let Some(short) = name.strip_suffix(kind) {
            primary.push(short.to_owned());
        }
    }
    let mut secondary = Vec::new();
    for n in &primary {
        secondary.extend(super::abbreviations(n));
    }
    Names { primary, secondary }
}

/// The polygons of each record of a zipped shapefile (`<base>.shp`, `<base>.dbf`) and its
/// attributes, in record order. Polygons are grouped as the format winds them: an outer ring
/// clockwise, a hole anticlockwise inside its outer ring.
fn read_shapefile(zip: &Path, base: &str) -> Result<(Vec<Vec<Polygon>>, Vec<Attributes>)> {
    let file = std::fs::File::open(zip).with_context(|| format!("opening {}", zip.display()))?;
    let mut archive = zip::ZipArchive::new(file)?;
    let mut read = |name: String| -> Result<Vec<u8>> {
        let mut bytes = Vec::new();
        archive
            .by_name(&name)
            .with_context(|| format!("{}: no {name}", zip.display()))?
            .read_to_end(&mut bytes)?;
        Ok(bytes)
    };
    let shp = read(format!("{base}.shp"))?;
    let dbf = read(format!("{base}.dbf"))?;
    let shapes = shp_polygons(&shp)?;
    let rows = dbf_rows(&dbf)?;
    if shapes.len() != rows.len() {
        bail!(
            "{}: {} shapes but {} attribute rows",
            zip.display(),
            shapes.len(),
            rows.len()
        );
    }
    Ok((shapes, rows))
}

fn le_i32(b: &[u8], at: usize) -> Result<i32> {
    Ok(i32::from_le_bytes(
        b.get(at..at + 4).context("truncated")?.try_into()?,
    ))
}

fn le_f64(b: &[u8], at: usize) -> Result<f64> {
    Ok(f64::from_le_bytes(
        b.get(at..at + 8).context("truncated")?.try_into()?,
    ))
}

/// The polygons of each record of a `.shp` file of polygons (shape type 5).
fn shp_polygons(b: &[u8]) -> Result<Vec<Vec<Polygon>>> {
    let mut out = Vec::new();
    let mut at = 100;
    while at + 8 <= b.len() {
        let words = i32::from_be_bytes(b[at + 4..at + 8].try_into()?);
        let length = usize::try_from(words)? * 2;
        let record = b.get(at + 8..at + 8 + length).context("truncated record")?;
        at += 8 + length;
        match le_i32(record, 0)? {
            0 => {
                out.push(Vec::new());
                continue;
            }
            5 => {}
            other => bail!("shape type {other} is not a polygon"),
        }
        let parts = usize::try_from(le_i32(record, 36)?)?;
        let points = usize::try_from(le_i32(record, 40)?)?;
        let mut starts = Vec::with_capacity(parts + 1);
        for i in 0..parts {
            starts.push(usize::try_from(le_i32(record, 44 + 4 * i)?)?);
        }
        starts.push(points);
        let base = 44 + 4 * parts;
        let mut rings: Vec<Ring> = Vec::new();
        for w in starts.windows(2) {
            let mut ring = Vec::with_capacity(w[1] - w[0]);
            for i in w[0]..w[1] {
                ring.push((
                    le_f64(record, base + 16 * i)?,
                    le_f64(record, base + 16 * i + 8)?,
                ));
            }
            rings.push(ring);
        }
        out.push(group(rings));
    }
    Ok(out)
}

/// Rings as polygons: each clockwise ring an outer ring, each anticlockwise one a hole of the
/// outer ring that holds its first point (an outer ring of its own when none does).
fn group(rings: Vec<Ring>) -> Vec<Polygon> {
    let (outers, holes): (Vec<Ring>, Vec<Ring>) = rings
        .into_iter()
        .partition(|r| rfm_geo::shapes::area(r) <= 0.0);
    let mut polygons: Vec<Polygon> = outers.into_iter().map(|r| vec![r]).collect();
    for hole in holes {
        let Some(&p) = hole.first() else { continue };
        match polygons.iter_mut().find(|poly| inside(p, &poly[0])) {
            Some(poly) => poly.push(hole),
            None => polygons.push(vec![hole]),
        }
    }
    polygons
}

/// Whether `p` lies inside `ring` (even-odd rule).
fn inside(p: (f64, f64), ring: &[(f64, f64)]) -> bool {
    let mut odd = false;
    for w in ring.windows(2) {
        let ((x1, y1), (x2, y2)) = (w[0], w[1]);
        if (y1 > p.1) != (y2 > p.1) && p.0 < x1 + (p.1 - y1) * (x2 - x1) / (y2 - y1) {
            odd = !odd;
        }
    }
    odd
}

/// The attribute rows of a `.dbf` file, by field name, values trimmed.
fn dbf_rows(b: &[u8]) -> Result<Vec<BTreeMap<String, String>>> {
    let count = u32::from_le_bytes(b.get(4..8).context("truncated dbf")?.try_into()?);
    let header = usize::from(u16::from_le_bytes(b[8..10].try_into()?));
    let length = usize::from(u16::from_le_bytes(b[10..12].try_into()?));
    let mut fields = Vec::new();
    let mut at = 32;
    while b.get(at).is_some_and(|&c| c != 0x0D) {
        let name: String = b[at..at + 11]
            .iter()
            .take_while(|&&c| c != 0)
            .map(|&c| char::from(c))
            .collect();
        fields.push((name, usize::from(b[at + 16])));
        at += 32;
    }
    let mut rows = Vec::new();
    for i in 0..usize::try_from(count)? {
        let start = header + i * length;
        let record = b
            .get(start..start + length)
            .context("truncated dbf record")?;
        let mut row = BTreeMap::new();
        let mut p = 1;
        for (name, width) in &fields {
            let value = String::from_utf8_lossy(&record[p..p + width])
                .trim()
                .to_owned();
            row.insert(name.clone(), value);
            p += width;
        }
        rows.push(row);
    }
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::{cbsa_names, county_names, group};

    #[test]
    fn a_countys_short_name_is_primary_and_an_independent_citys_secondary() {
        let county = county_names("St. Johns County", "12109");
        assert!(county.primary.contains(&"St. Johns".to_owned()));
        assert!(county.secondary.contains(&"Saint Johns County".to_owned()));
        let city = county_names("Richmond city", "51760");
        assert!(!city.primary.contains(&"Richmond".to_owned()));
        assert!(city.secondary.contains(&"Richmond".to_owned()));
        assert!(
            county_names("Autauga County", "01001")
                .secondary
                .contains(&"1001".to_owned())
        );
    }

    #[test]
    fn a_cbsa_is_spelled_by_its_code_and_its_name_with_and_without_its_kind() {
        let n = cbsa_names("Abilene, TX Metro Area", "10180");
        for s in ["Abilene, TX Metro Area", "Abilene, TX", "10180"] {
            assert!(n.primary.contains(&s.to_owned()), "{s}");
        }
    }

    #[test]
    fn a_hole_joins_the_outer_ring_that_holds_it() {
        let outer = vec![(0.0, 0.0), (0.0, 4.0), (4.0, 4.0), (4.0, 0.0), (0.0, 0.0)];
        let hole = vec![(1.0, 1.0), (2.0, 1.0), (2.0, 2.0), (1.0, 2.0), (1.0, 1.0)];
        let island = vec![
            (9.0, 9.0),
            (9.0, 10.0),
            (10.0, 10.0),
            (10.0, 9.0),
            (9.0, 9.0),
        ];
        let polygons = group(vec![outer, hole, island]);
        assert_eq!(polygons.len(), 2);
        assert_eq!(polygons[0].len(), 2);
    }
}
