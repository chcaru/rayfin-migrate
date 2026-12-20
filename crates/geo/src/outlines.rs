//! The outlines of areas the kit draws (`packages/kit/geo`: `countries.json`, one file per
//! country under `regions/`, and the US counties and metro areas under `counties/` and
//! `metros/`), read back by gazetteer id for gate G1's rule for a generated coordinate (an area
//! passes when Tableau's point lies inside the app's outline of it).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::Value;

/// Rings of `[longitude, latitude]` points: the outer boundary first, then holes.
pub type Rings = Vec<Vec<[f64; 2]>>;

/// The kit's outlines, by gazetteer id: the polygons of each area.
#[derive(Debug, Clone, Default)]
pub struct Outlines(BTreeMap<String, Vec<Rings>>);

/// An error reading the outlines.
#[derive(Debug, thiserror::Error)]
#[error("{path}: {message}")]
pub struct ReadError {
    /// The file or directory.
    pub path: PathBuf,
    /// What went wrong.
    pub message: String,
}

impl Outlines {
    /// Reads `countries.json` and every file of `regions/`, `counties/` and `metros/` in `dir`
    /// (the last two when present).
    ///
    /// # Errors
    ///
    /// A file cannot be read or is not JSON.
    pub fn read(dir: &Path) -> Result<Self, ReadError> {
        let error = |path: &Path, message: String| ReadError {
            path: path.to_owned(),
            message,
        };
        let mut files = vec![dir.join("countries.json")];
        for (folder, required) in [("regions", true), ("counties", false), ("metros", false)] {
            let folder = dir.join(folder);
            if !required && !folder.is_dir() {
                continue;
            }
            let mut entries: Vec<PathBuf> = std::fs::read_dir(&folder)
                .map_err(|e| error(&folder, e.to_string()))?
                .filter_map(Result::ok)
                .map(|e| e.path())
                .collect();
            entries.sort();
            files.extend(entries);
        }
        let mut out = BTreeMap::new();
        for file in files {
            let text = std::fs::read_to_string(&file).map_err(|e| error(&file, e.to_string()))?;
            let doc: Value =
                serde_json::from_str(&text).map_err(|e| error(&file, e.to_string()))?;
            for f in doc["features"].as_array().into_iter().flatten() {
                let Some(id) = f["id"].as_str() else { continue };
                let polygons: Vec<Rings> = match f["geometry"]["type"].as_str() {
                    Some("Polygon") => vec![rings(&f["geometry"]["coordinates"])],
                    Some("MultiPolygon") => f["geometry"]["coordinates"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(rings)
                        .collect(),
                    _ => continue,
                };
                out.insert(id.to_owned(), polygons);
            }
        }
        Ok(Self(out))
    }

    /// The first `packages/kit/geo` found in `start` or one of its ancestors.
    #[must_use]
    pub fn locate(start: &Path) -> Option<PathBuf> {
        start
            .ancestors()
            .map(|a| a.join("packages").join("kit").join("geo"))
            .find(|d| d.join("countries.json").is_file())
    }

    /// The polygons of an area.
    #[must_use]
    pub fn get(&self, id: &str) -> Option<&[Rings]> {
        self.0.get(id).map(Vec::as_slice)
    }

    /// How many areas.
    #[must_use]
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Whether there are none.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

fn rings(polygon: &Value) -> Rings {
    polygon
        .as_array()
        .into_iter()
        .flatten()
        .map(|ring| {
            ring.as_array()
                .into_iter()
                .flatten()
                .filter_map(|p| Some([p.get(0)?.as_f64()?, p.get(1)?.as_f64()?]))
                .collect()
        })
        .collect()
}
