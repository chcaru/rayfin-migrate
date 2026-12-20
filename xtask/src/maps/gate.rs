//! `cargo xtask maps gate`: G1's rule for a generated coordinate
//! (`rfm_validate::gates::g1::geo`), run offline over public workbooks and their captures.
//!
//! For each map worksheet of a capture (one with Tableau's generated latitude and longitude), the
//! member is the finest geographic role of the view and its parent the next coarser one when the
//! view holds it, as the planner's lookup takes them. The app's coordinate is the bundled
//! gazetteer's (the staged table holds exactly its values); an area's outline is the kit's. The
//! reports name the cases and their members and are written outside the repository.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use rfm_geo::Role;
use rfm_geo::census::Locations;
use rfm_geo::gazetteer::{Gazetteer, Resolution};
use rfm_validate::gates::g1::geo::{self, GeoMember, GeoReport, GeoRule, Placed, Verdict};
use serde::Serialize;
use serde_json::Value;

/// A member and its parent's text, as a row of the capture names them.
type MemberKey = (String, Option<String>);

/// The kit's outlines, read through [`rfm_geo::outlines`].
struct Outlines(rfm_geo::outlines::Outlines);

impl Outlines {
    fn read(dir: &Path) -> Result<Self> {
        Ok(Self(rfm_geo::outlines::Outlines::read(dir)?))
    }

    fn outside_km(&self, id: &str, latitude: f64, longitude: f64) -> Option<f64> {
        self.0
            .get(id)
            .map(|polygons| geo::outside_polygons_km(polygons, latitude, longitude))
    }
}

/// One map worksheet's result.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct SheetResult {
    case: String,
    worksheet: String,
    role: String,
    parent: Option<String>,
    /// Members the gazetteer finds in several places (no parent in the view to choose).
    ambiguous: usize,
    report: GeoReport,
}

/// Runs the gate over the cases and writes `g1-geo.json` and `g1-geo.md` into `out`.
///
/// # Errors
///
/// A case has no workbook or capture, or a file does not parse.
pub fn gate(cases: &[PathBuf], out: &Path) -> Result<()> {
    let gazetteer =
        Gazetteer::bundled().map_err(|e| anyhow::anyhow!("the bundled gazetteer: {e:?}"))?;
    let outlines = Outlines::read(Path::new("packages/kit/geo"))?;
    let rule = GeoRule::default();
    let (mut planned, mut settled) = (Vec::new(), Vec::new());
    for case in cases {
        planned.extend(run_case(case, &gazetteer, &outlines, rule, false)?);
        settled.extend(run_case(case, &gazetteer, &outlines, rule, true)?);
    }
    std::fs::create_dir_all(out)?;
    std::fs::write(
        out.join("g1-geo.json"),
        serde_json::to_string_pretty(
            &serde_json::json!({ "planned": planned, "withLocationSettings": settled }),
        )?,
    )?;
    let summary = format!(
        "## As the plan looks members up\n\n{}\n## With the workbook's location settings (default country, hand matches)\n\n{}",
        summary(&planned),
        summary(&settled)
    );
    std::fs::write(out.join("g1-geo.md"), &summary)?;
    print!("{summary}");
    Ok(())
}

fn run_case(
    case: &Path,
    gazetteer: &Gazetteer,
    outlines: &Outlines,
    rule: GeoRule,
    settings: bool,
) -> Result<Vec<SheetResult>> {
    let name = case
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let workbook = std::fs::read_dir(case)
        .with_context(|| format!("read {}", case.display()))?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .find(|p| {
            p.extension()
                .is_some_and(|x| x.eq_ignore_ascii_case("twbx") || x.eq_ignore_ascii_case("twb"))
        })
        .with_context(|| format!("{} has no workbook", case.display()))?;
    let xml = rfm_tableau::open(&workbook)
        .map_err(|e| anyhow::anyhow!("open {}: {e}", workbook.display()))?
        .xml;
    let roles = rfm_geo::census::column_roles(&xml)?;
    let locations = rfm_geo::census::locations(&xml)?;
    let capture: Value = serde_json::from_str(
        &std::fs::read_to_string(case.join("capture.json")).context("capture.json")?,
    )?;
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    let sheets = capture["scenarios"][0]["sheets"].as_array();
    for ws in sheets
        .into_iter()
        .flatten()
        .flat_map(|s| s["worksheets"].as_array().into_iter().flatten())
    {
        let Some(sheet) = ws["name"].as_str() else {
            continue;
        };
        // A worksheet shown on several dashboards is judged once, where its data was read.
        if seen.contains(sheet) {
            continue;
        }
        let judge = Judge {
            roles: &roles,
            locations: &locations,
            settings,
            gazetteer,
            outlines,
            rule,
        };
        if let Some(result) = run_sheet(&name, sheet, &ws["data"], &judge) {
            seen.insert(sheet.to_owned());
            out.push(result);
        }
    }
    if out.is_empty() && !settings {
        eprintln!("{name}: the capture holds no map worksheet with generated coordinates");
    }
    Ok(out)
}

/// `[datasource].[derivation:Name:type]` as the datasource and the column (`[Name]`).
fn field_column(field_id: &str) -> Option<(String, String)> {
    let (source, column) = field_id.strip_prefix('[')?.split_once("].[")?;
    let column = column.strip_suffix(']')?;
    let parts: Vec<&str> = column.split(':').collect();
    let local = match parts.as_slice() {
        [_, middle @ .., _] if !middle.is_empty() => middle.join(":"),
        _ => column.to_owned(),
    };
    Some((source.to_owned(), format!("[{local}]")))
}

fn text(cell: &Value) -> Option<String> {
    match &cell["value"] {
        Value::Null => None,
        Value::String(s) => Some(s.clone()),
        other => Some(other.to_string()),
    }
}

/// What judging a worksheet needs.
struct Judge<'a> {
    roles: &'a BTreeMap<(String, String), Role>,
    locations: &'a Locations,
    /// Whether the workbook's location settings (default country, hand matches) are applied.
    settings: bool,
    gazetteer: &'a Gazetteer,
    outlines: &'a Outlines,
    rule: GeoRule,
}

fn run_sheet(case: &str, sheet: &str, data: &Value, cx: &Judge<'_>) -> Option<SheetResult> {
    let columns = data["columns"].as_array()?;
    let named = |n: &str| {
        columns
            .iter()
            .position(|c| c["fieldName"].as_str() == Some(n))
    };
    let (lat, lon) = (
        named("Latitude (generated)")?,
        named("Longitude (generated)")?,
    );
    let places: Vec<(usize, Role, (String, String))> = columns
        .iter()
        .enumerate()
        .filter_map(|(i, c)| {
            let key = field_column(c["fieldId"].as_str()?)?;
            cx.roles
                .get(&key)
                .filter(|r| r.is_place())
                .map(|r| (i, r.clone(), key.clone()))
        })
        .collect();
    // A layer's aggregated place (`attr:City` beside the city's own `none:City`) is as fine as
    // the dimension, and its rows are the coarser layer's: the dimension is the member.
    let dimension = |i: usize| {
        columns[i]["fieldId"]
            .as_str()
            .is_some_and(|f| f.contains(".[none:"))
    };
    let (member_at, role, column) = places
        .iter()
        .max_by_key(|(i, r, _)| (r.fineness(), dimension(*i)))?
        .clone();
    let territory = cx.locations.territories.contains(&column);
    let hand = cx.locations.matches.get(&column).filter(|_| cx.settings);
    let country = cx.locations.country(&column.0).filter(|_| cx.settings);
    let parent_level = role.level().and_then(rfm_geo::gazetteer::parent_level);
    let parent = parent_level.and_then(|pl| places.iter().find(|(_, r, _)| r.level() == Some(pl)));
    // A row that holds a spatial object (a point or line the workbook makes) is placed at that
    // object, not at a member: it is not the gazetteer's case.
    let rows = data["rows"].as_array().map_or(&[][..], Vec::as_slice);
    let spatial: Vec<usize> = (0..columns.len())
        .filter(|&i| {
            rows.iter().any(|r| {
                r.get(i)
                    .and_then(|c| c["value"].as_str())
                    .is_some_and(|s| s.starts_with("GEOGRAPHY("))
            })
        })
        .collect();
    let mut members: BTreeMap<MemberKey, Option<(f64, f64)>> = BTreeMap::new();
    for row in rows {
        if spatial
            .iter()
            .any(|&i| row.get(i).and_then(text).is_some_and(|s| !s.is_empty()))
        {
            continue;
        }
        let Some(member) = row.get(member_at).and_then(text) else {
            continue;
        };
        let parent_text = parent.and_then(|(i, _, _)| row.get(*i).and_then(text));
        let point = row
            .get(lat)
            .and_then(|c| c["value"].as_f64())
            .zip(row.get(lon).and_then(|c| c["value"].as_f64()));
        let slot = members.entry((member, parent_text)).or_insert(point);
        if slot.is_none() {
            *slot = point;
        }
    }
    if members.is_empty() {
        if !cx.settings {
            eprintln!("{case}: a worksheet whose marks are all spatial objects is left out");
        }
        return None;
    }
    let area = matches!(role, Role::Country | Role::State);
    let mut ambiguous = 0;
    let geo_members: Vec<GeoMember> = members
        .into_iter()
        .map(|((member, parent_text), tableau)| {
            let app = role.level().filter(|_| !territory).and_then(|level| {
                let parent = parent_text.as_deref();
                // A hand match names the place in Tableau's own spelling; when the gazetteer
                // does not know that spelling, the member's own is tried.
                let by_hand = hand
                    .and_then(|h| h.get(&member))
                    .map(|place| cx.gazetteer.resolve_in(level, place, parent, country))
                    .filter(|r| !matches!(r, Resolution::Unresolved));
                match by_hand
                    .unwrap_or_else(|| cx.gazetteer.resolve_in(level, &member, parent, country))
                {
                    Resolution::Resolved(e) => Some(Placed {
                        latitude: e.latitude,
                        longitude: e.longitude,
                        area: area.then(|| e.id.clone()),
                        source: Some(e.source.to_owned()),
                    }),
                    Resolution::Ambiguous(_) => {
                        ambiguous += 1;
                        None
                    }
                    Resolution::Unresolved => None,
                }
            });
            GeoMember {
                member: std::iter::once(member).chain(parent_text).collect(),
                tableau,
                app,
            }
        })
        .collect();
    let report = geo::check(&geo_members, area, cx.rule, &|id, la, lo| {
        cx.outlines.outside_km(id, la, lo)
    });
    Some(SheetResult {
        case: case.to_owned(),
        worksheet: sheet.to_owned(),
        role: if territory {
            format!("{} (custom territory)", role.label())
        } else {
            role.label()
        },
        parent: parent.map(|(_, r, _)| r.label()),
        ambiguous,
        report,
    })
}

fn quantile(sorted: &[f64], q: f64) -> f64 {
    if sorted.is_empty() {
        return f64::NAN;
    }
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::cast_precision_loss
    )]
    let i = ((sorted.len() - 1) as f64 * q).round() as usize;
    sorted.get(i).copied().unwrap_or(f64::NAN)
}

/// Per role, over the worksheets of every case.
#[derive(Default)]
struct RoleRow {
    sheets: usize,
    members: usize,
    tableau: usize,
    app: usize,
    both: usize,
    within: usize,
    app_unknown: usize,
    tableau_unknown: usize,
    ambiguous: usize,
    distances: Vec<f64>,
    outside: Vec<f64>,
}

impl RoleRow {
    fn add(&mut self, r: &SheetResult) {
        self.sheets += 1;
        self.ambiguous += r.ambiguous;
        for f in &r.report.findings {
            self.members += 1;
            match f.verdict {
                Verdict::Within | Verdict::Beyond => {
                    self.tableau += 1;
                    self.app += 1;
                    self.both += 1;
                }
                Verdict::AppUnknown => {
                    self.tableau += 1;
                    self.app_unknown += 1;
                }
                Verdict::TableauUnknown => {
                    self.app += 1;
                    self.tableau_unknown += 1;
                }
                Verdict::BothUnknown => {}
            }
            if f.verdict == Verdict::Within {
                self.within += 1;
            }
            self.distances.extend(f.distance_km);
            self.outside.extend(f.outside_km);
        }
    }
}

/// The per-role table: members, resolution on each side, the rule's verdicts, and how many
/// members each margin would leave out.
fn summary(results: &[SheetResult]) -> String {
    let mut by_role: BTreeMap<String, RoleRow> = BTreeMap::new();
    for r in results {
        by_role.entry(r.role.clone()).or_default().add(r);
    }
    let mut s = String::from(
        "| Role | Worksheets | Members | Tableau resolves | App resolves | Both | Within the \
         margin | Tableau only | App only | Ambiguous | Distance median / p95 / max (km) | \
         Outside the outline: members > 0 / > 10 / > 25 / > 50 km |\n\
         |---|---|---|---|---|---|---|---|---|---|---|---|\n",
    );
    for (role, row) in &mut by_role {
        row.distances.sort_by(f64::total_cmp);
        row.outside.sort_by(f64::total_cmp);
        let over = |m: f64| row.outside.iter().filter(|&&x| x > m).count();
        let outside = if row.outside.is_empty() {
            "no outline".to_owned()
        } else {
            format!(
                "{} / {} / {} / {} of {}",
                over(0.0),
                over(10.0),
                over(25.0),
                over(50.0),
                row.outside.len()
            )
        };
        let _ = writeln!(
            s,
            "| {role} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {:.1} / {:.1} / {:.1} | \
             {outside} |",
            row.sheets,
            row.members,
            row.tableau,
            row.app,
            row.both,
            row.within,
            row.app_unknown,
            row.tableau_unknown,
            row.ambiguous,
            quantile(&row.distances, 0.5),
            quantile(&row.distances, 0.95),
            row.distances.last().copied().unwrap_or(f64::NAN),
        );
    }
    s.push_str(
        "\nRoles judged by distance, members beyond each distance (both resolved):\n\n\
         | Role | > 10 | > 25 | > 50 | > 100 km |\n|---|---|---|---|---|\n",
    );
    for (role, row) in &by_role {
        if !row.outside.is_empty() {
            continue;
        }
        let over = |m: f64| row.distances.iter().filter(|&&x| x > m).count();
        let _ = writeln!(
            s,
            "| {role} | {} | {} | {} | {} of {} |",
            over(10.0),
            over(25.0),
            over(50.0),
            over(100.0),
            row.distances.len()
        );
    }
    s
}

#[cfg(test)]
mod tests {
    use super::field_column;

    #[test]
    fn a_field_id_names_its_datasource_and_column() {
        assert_eq!(
            field_column("[federated.abc].[none:State:nk]"),
            Some(("federated.abc".to_owned(), "[State]".to_owned()))
        );
        assert_eq!(
            field_column("[federated.abc].[Country]"),
            Some(("federated.abc".to_owned(), "[Country]".to_owned()))
        );
        assert_eq!(field_column("State"), None);
    }
}
