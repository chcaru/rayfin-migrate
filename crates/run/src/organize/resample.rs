//! A portfolio fabricated from a real one by resampling, to measure `organize` at a size no
//! inventory at hand has: each fabricated workbook is a real profile with about half of its
//! worksheets and calculations exchanged for another's, most made distinct in content and data,
//! some left as copies or as readers of the same data. Its counts mean nothing; its cost does.

use std::path::Path;

use rfm_ir::organize::{INVENTORY_VERSION, Inventory, InventoryWorkbook, Origin};

use super::profile::Profile;
use crate::{Error, util};

/// Of the fabricated workbooks, the share (per thousand) made distinct in content and data…
const DISTINCT: u64 = 800;
/// …left an exact copy of its source…
const COPY: u64 = 100;
// …and the rest distinct in content, reading its source's data.

/// A deterministic generator (SplitMix64).
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }

    fn per_mille(&mut self) -> u64 {
        self.next() % 1000
    }
}

/// Reads the profiles of an earlier `organize` output directory.
///
/// # Errors
///
/// I/O and JSON errors.
pub fn read_profiles(out: &Path) -> Result<Vec<Profile>, Error> {
    let dir = out.join("profiles");
    let mut profiles = Vec::new();
    for name in util::files(&dir, &|name, is_dir| !is_dir && name.ends_with(".json"))? {
        profiles.push(util::read_json::<Profile>(&dir.join(name))?);
    }
    profiles.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(profiles)
}

/// `n` workbooks fabricated from the profiled ones of `sources`, with `seed`; their files are
/// their sources' (relative to the same directory).
///
/// # Errors
///
/// [`Error::Usage`] when no source has an entry.
pub fn resample(
    sources: &[Profile],
    n: usize,
    seed: u64,
) -> Result<(Inventory, Vec<Profile>), Error> {
    let sources: Vec<&Profile> = sources.iter().filter(|p| p.entry.is_some()).collect();
    if sources.is_empty() {
        return Err(Error::Usage("no profiled workbook to resample".into()));
    }
    let mut rng = Rng(seed);
    let mut workbooks = Vec::with_capacity(n);
    let mut profiles = Vec::with_capacity(n);
    for i in 0..n {
        let base = sources[rng.below(sources.len())];
        let mut profile = base.clone();
        profile.id = format!("r{i:05}");
        let Some(entry) = profile.entry.as_mut() else {
            continue;
        };
        entry.slug = format!("{}-r{i}", entry.slug);
        let kind = rng.per_mille();
        if kind < DISTINCT + COPY {
            for sheet in &mut entry.fingerprints.worksheets {
                if rng.next().is_multiple_of(2) {
                    let other = sources[rng.below(sources.len())];
                    let sheets = other
                        .entry
                        .as_ref()
                        .map(|e| &e.fingerprints.worksheets[..])
                        .unwrap_or_default();
                    if !sheets.is_empty() {
                        *sheet = sheets[rng.below(sheets.len())].clone();
                    }
                }
            }
            for calc in &mut entry.fingerprints.calcs {
                if rng.next().is_multiple_of(2) {
                    let other = sources[rng.below(sources.len())];
                    let calcs = other
                        .entry
                        .as_ref()
                        .map(|e| &e.fingerprints.calcs[..])
                        .unwrap_or_default();
                    if !calcs.is_empty() {
                        *calc = calcs[rng.below(calcs.len())].clone();
                    }
                }
            }
        }
        let tag = |text: &str| util::sha256(format!("{text}\n{i}").as_bytes())[..16].to_owned();
        if !(DISTINCT..DISTINCT + COPY).contains(&kind) {
            entry.source.content_sha256 = entry.source.content_sha256.as_deref().map(tag);
        }
        if kind < DISTINCT {
            for data in &mut profile.data {
                data.extract = data.extract.as_deref().map(tag);
                data.connection = data.connection.as_deref().map(tag);
                data.published = data.published.as_deref().map(tag);
            }
        }
        workbooks.push(InventoryWorkbook {
            id: profile.id.clone(),
            file: profile.file.clone(),
            name: None,
            project: None,
            owner: None,
            view: None,
            published: None,
            updated: None,
            usage: None,
            data_sources: Vec::new(),
            file_sha256: None,
        });
        profiles.push(profile);
    }
    Ok((
        Inventory {
            version: INVENTORY_VERSION,
            origin: Origin::Directory {
                method: Some(format!(
                    "{n} workbooks resampled from {} profiles",
                    sources.len()
                )),
            },
            taken_at: None,
            workbooks,
            data_sources: Vec::new(),
        },
        profiles,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resampling_is_deterministic_and_makes_some_copies() {
        let sources: Vec<Profile> = (0..5)
            .map(|i| {
                super::super::analyze::tests::profile(&format!("p{i}"), 3, 2, "data x", Vec::new())
            })
            .collect();
        let (inventory, a) = resample(&sources, 200, 7).unwrap();
        let (_, b) = resample(&sources, 200, 7).unwrap();
        assert_eq!(a, b);
        assert_eq!(inventory.workbooks.len(), 200);
        let contents: std::collections::BTreeSet<_> = a
            .iter()
            .filter_map(|p| p.entry.as_ref()?.source.content_sha256.clone())
            .collect();
        assert!(
            contents.len() < 200 && contents.len() > 150,
            "{}",
            contents.len()
        );
    }
}
