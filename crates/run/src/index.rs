//! The pattern index, version 0 (architecture section 11): fingerprint to instances across a
//! fleet, derived from the fingerprints each catalog entry stores, and the ranked clusters that
//! are the backlog of promotion candidates.
//!
//! The index is a pure function of the set of catalog files: each file contributes its
//! instances, and the index is their union, so indexing entries one at a time, in any order,
//! gives the same index as indexing them together. It is kept as a cache next to the fleet
//! (by default under `.git/rayfin-migrate/`, never committed) keyed on each file's content
//! digest: a refresh parses only the files whose content changed and can always be rebuilt from
//! scratch with the same result.
//!
//! Every level the catalog holds is indexed: worksheets (structural and coarse), calculations,
//! data sources, zone groups, dashboards, assets and style, and the workbook's content (two
//! entries with one content are the same workbook landed twice: reported as duplicates, not as
//! a candidate). Within a coarse cluster the worksheets' structural features are compared: the
//! features every instance has are the shared structure, the others what a component's props
//! would carry. Decisions on clusters are kept in the fleet under `patterns/decisions/`
//! ([`PatternDecision`]); a decided cluster is not proposed again, and a deferred one is
//! proposed again once it reaches its count. A promoted cluster reports which of its instances
//! the component draws (the catalog's `component` of a worksheet) and which are still to adopt
//! it: a new workbook with the same pattern joins it at once, with no decision to make.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use rfm_ir::catalog::{
    CatalogEntry, CatalogSource, Fingerprints, PatternDecision, PatternKind, parse_entry, yaml,
};
use rfm_ir::gates::ToolIdentity;
use serde::{Deserialize, Serialize};

use crate::{Error, catalog, fingerprint, util};

pub mod proposal;

/// Version of the cache's format; a cache of another version is rebuilt.
pub const INDEX_VERSION: u32 = 2;

/// The header comment of a decision file.
pub const DECISION_HEADER: &str = "A decision on a cluster of repeated implementations, read by `rayfin-migrate fleet index`\n(see catalog/README.md). A promoted or rejected cluster is not proposed again; a deferred one\nis proposed again when it reaches `until` instances.";

/// Where decisions are kept in a fleet.
pub const DECISIONS_DIR: &str = "patterns/decisions";

/// One occurrence of a fingerprint.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Instance {
    /// The app's slug.
    pub app: String,
    /// The worksheet, calculation or other item.
    pub item: String,
    /// The library composite that draws the worksheet, when one does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub component: Option<String>,
}

/// One fingerprinted item of a catalog entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Item {
    /// What the fingerprint describes.
    pub kind: PatternKind,
    /// The fingerprint.
    pub fingerprint: String,
    /// The canonical text it is the digest of.
    pub text: String,
    /// The worksheet, calculation or other item.
    pub item: String,
    /// The library composite that draws the worksheet, when one does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub component: Option<String>,
}

/// What one catalog file contributes to the index.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Contribution {
    /// The SHA-256 of the file's content: the cache key.
    pub sha256: String,
    /// The app's slug, when the file could be read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slug: Option<String>,
    /// The fingerprinted items.
    #[serde(default)]
    pub items: Vec<Item>,
    /// Why the file contributes nothing, when it does not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skipped: Option<String>,
    /// When the entry's fingerprints are not this tool's (another scheme or vocabulary, or none):
    /// what they are and the workbook to profile again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stale: Option<Stale>,
}

/// An entry whose fingerprints are not comparable with this tool's: set aside, or profiled again
/// from its workbook ([`Reprofile`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Stale {
    /// The entry's fingerprint scheme (0 when it has no fingerprints).
    pub scheme: u32,
    /// The entry's vocabulary (0 when unversioned or absent).
    pub vocabulary: u32,
    /// The workbook's file name.
    pub workbook: String,
    /// The workbook's content digest the entry records (or its file digest, on an entry upgraded
    /// from format 1): what finds the workbook to profile again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// Whether the items are the workbook profiled again by this tool.
    #[serde(default)]
    pub reprofiled: bool,
}

impl Contribution {
    /// The contribution of a catalog file's text, for this tool's fingerprints.
    #[must_use]
    pub fn of(text: &str) -> Self {
        Self::against(text, fingerprint::SCHEME, fingerprint::VOCABULARY)
    }

    /// The contribution of a catalog file's text, for fingerprints of `scheme` and `vocabulary`:
    /// an entry of others contributes nothing and is [`Stale`].
    #[must_use]
    pub fn against(text: &str, scheme: u32, vocabulary: u32) -> Self {
        let sha256 = util::sha256(text.as_bytes());
        let skip = |slug: Option<String>, why: String| Self {
            sha256: sha256.clone(),
            slug,
            items: Vec::new(),
            skipped: Some(why),
            stale: None,
        };
        let stored = match parse_entry(text) {
            Ok(stored) => stored,
            Err(error) => return skip(None, format!("not readable: {error}")),
        };
        let slug = stored.slug().to_owned();
        let source = &stored.entry().source;
        let stale = |scheme_of: u32, vocabulary_of: u32| Stale {
            scheme: scheme_of,
            vocabulary: vocabulary_of,
            workbook: source.workbook.clone(),
            source: source
                .content_sha256
                .clone()
                .or_else(|| source.file_sha256.clone()),
            reprofiled: false,
        };
        let Some(prints) = stored.fingerprints() else {
            return Self {
                stale: Some(stale(0, 0)),
                ..skip(Some(slug), format!("no fingerprints: {SET_ASIDE}"))
            };
        };
        if prints.scheme != scheme || prints.vocabulary != vocabulary {
            return Self {
                stale: Some(stale(prints.scheme, prints.vocabulary)),
                ..skip(
                    Some(slug),
                    format!(
                        "fingerprints of scheme {} vocabulary {} are not this tool's (scheme \
                         {scheme}, vocabulary {vocabulary}): {SET_ASIDE}",
                        prints.scheme, prints.vocabulary
                    ),
                )
            };
        }
        Self {
            sha256,
            slug: Some(slug),
            items: items(source, prints),
            skipped: None,
            stale: None,
        }
    }
}

/// What a person does about an entry set aside.
const SET_ASIDE: &str = "set aside; give its workbook to `fleet index --workbooks` to profile it \
                         again, or migrate the app again";

/// The fingerprinted items of an entry.
fn items(source: &CatalogSource, prints: &Fingerprints) -> Vec<Item> {
    let mut items = Vec::new();
    let content = source
        .content_sha256
        .as_ref()
        .map(|d| ("content", d))
        .or_else(|| source.file_sha256.as_ref().map(|d| ("file", d)));
    if let Some((what, digest)) = content {
        items.push(Item {
            kind: PatternKind::Workbook,
            fingerprint: digest.chars().take(16).collect(),
            text: format!("{what}={digest}"),
            item: source.workbook.clone(),
            component: None,
        });
    }
    for sheet in &prints.worksheets {
        items.push(Item {
            kind: PatternKind::Structural,
            fingerprint: sheet.structural.clone(),
            text: sheet.structural_text.clone(),
            item: sheet.worksheet.clone(),
            component: sheet.component.clone(),
        });
        items.push(Item {
            kind: PatternKind::Coarse,
            fingerprint: sheet.coarse.clone(),
            text: sheet.coarse_text.clone(),
            item: sheet.worksheet.clone(),
            component: sheet.component.clone(),
        });
    }
    for calc in &prints.calcs {
        items.push(Item {
            kind: PatternKind::Calc,
            fingerprint: calc.template.clone(),
            text: calc.template_text.clone(),
            item: calc.calc.clone(),
            component: None,
        });
    }
    for pattern in &prints.patterns {
        items.push(Item {
            kind: pattern.kind,
            fingerprint: pattern.fingerprint.clone(),
            text: pattern.text.clone(),
            item: pattern.item.clone(),
            component: None,
        });
    }
    items
}

/// Profiles the workbooks of stale entries again ([`refresh_with`]): the workbooks of a
/// directory, found by the content digest their entries record, and the profiler.
pub struct Reprofile<'a> {
    dir: PathBuf,
    profiler: &'a Reprofiler<'a>,
    found: std::cell::OnceCell<Result<BTreeMap<String, PathBuf>, String>>,
}

/// Profiles one workbook: its fingerprints as this tool writes them, or why not.
pub type Reprofiler<'a> = dyn Fn(&Path) -> Result<Fingerprints, String> + 'a;

impl<'a> Reprofile<'a> {
    /// The workbooks under `dir` (`.twb` and `.twbx`, at any depth), listed and digested only
    /// when an entry is stale.
    #[must_use]
    pub fn new(dir: &Path, profiler: &'a Reprofiler<'a>) -> Self {
        Self {
            dir: dir.to_path_buf(),
            profiler,
            found: std::cell::OnceCell::new(),
        }
    }

    /// The workbooks by content digest and by file digest.
    fn workbooks(&self) -> Result<&BTreeMap<String, PathBuf>, String> {
        self.found
            .get_or_init(|| {
                let files = util::files(&self.dir, &|path, is_dir| {
                    let lower = path.to_lowercase();
                    is_dir || lower.ends_with(".twb") || lower.ends_with(".twbx")
                })
                .map_err(|e| e.to_string())?;
                let mut by_digest = BTreeMap::new();
                for file in files {
                    let path = util::join(&self.dir, &file);
                    let Ok(bytes) = std::fs::read(&path) else {
                        continue;
                    };
                    by_digest
                        .entry(util::sha256(&bytes))
                        .or_insert_with(|| path.clone());
                    if let Ok(content) = rfm_tableau::content_sha256(
                        std::io::Cursor::new(&bytes),
                        &file,
                        &rfm_tableau::Limits::default(),
                    ) {
                        by_digest.entry(content).or_insert(path);
                    }
                }
                Ok(by_digest)
            })
            .as_ref()
            .map_err(Clone::clone)
    }

    /// The contribution of a stale entry, profiled again from its workbook when it is in the
    /// directory; else the contribution as it was, saying why.
    fn apply(&self, text: &str, contribution: Contribution) -> Contribution {
        let Some(stale) = contribution.stale.as_ref().filter(|s| !s.reprofiled) else {
            return contribution;
        };
        let kept = |why: String| Contribution {
            skipped: Some(why),
            ..contribution.clone()
        };
        let path = match self.workbooks() {
            Ok(found) => stale.source.as_ref().and_then(|d| found.get(d)),
            Err(error) => return kept(format!("the workbooks cannot be listed: {error}")),
        };
        let Some(path) = path else {
            return kept(format!(
                "fingerprints of scheme {} vocabulary {} are not this tool's, and its workbook \
                 ({}) is not among the workbooks given: set aside",
                stale.scheme, stale.vocabulary, stale.workbook
            ));
        };
        let mut prints = match (self.profiler)(path) {
            Ok(prints) => prints,
            Err(error) => {
                return kept(format!(
                    "profiling its workbook ({}) again failed: {error}; set aside",
                    stale.workbook
                ));
            }
        };
        if prints.scheme != fingerprint::SCHEME || prints.vocabulary != fingerprint::VOCABULARY {
            return kept(
                "the profiler did not write this tool's fingerprints; set aside".to_owned(),
            );
        }
        let Ok(stored) = parse_entry(text) else {
            return contribution;
        };
        // Which composite draws a worksheet is the app's, not the fingerprints': kept.
        let components: BTreeMap<&str, &str> = stored
            .fingerprints()
            .map(|p| {
                p.worksheets
                    .iter()
                    .filter_map(|w| Some((w.worksheet.as_str(), w.component.as_deref()?)))
                    .collect()
            })
            .unwrap_or_default();
        for sheet in &mut prints.worksheets {
            if sheet.component.is_none() {
                sheet.component = components
                    .get(sheet.worksheet.as_str())
                    .map(|c| (*c).to_owned());
            }
        }
        Contribution {
            sha256: contribution.sha256.clone(),
            slug: contribution.slug.clone(),
            items: items(&stored.entry().source, &prints),
            skipped: None,
            stale: Some(Stale {
                reprofiled: true,
                ..stale.clone()
            }),
        }
    }
}

/// The instances of one fingerprint.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Pattern {
    /// The canonical text.
    pub text: String,
    /// The instances, sorted; an item can occur more than once in an app (two calculations of
    /// the same caption in different data sources).
    pub instances: Vec<Instance>,
}

/// Fingerprint to instances, per kind.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PatternIndex {
    /// The patterns by kind and fingerprint.
    pub patterns: BTreeMap<PatternKind, BTreeMap<String, Pattern>>,
}

impl PatternIndex {
    /// Adds a file's contribution. The result does not depend on the order of additions.
    pub fn add(&mut self, contribution: &Contribution) {
        let Some(app) = &contribution.slug else {
            return;
        };
        for item in &contribution.items {
            let pattern = self
                .patterns
                .entry(item.kind)
                .or_default()
                .entry(item.fingerprint.clone())
                .or_default();
            // Two texts with one digest would be a collision of the 64-bit prefix; keep the least
            // so that the index does not depend on order.
            if pattern.instances.is_empty() || item.text < pattern.text {
                pattern.text.clone_from(&item.text);
            }
            let instance = Instance {
                app: app.clone(),
                item: item.item.clone(),
                component: item.component.clone(),
            };
            let at = pattern.instances.partition_point(|i| *i <= instance);
            pattern.instances.insert(at, instance);
        }
    }

    /// The index of the given contributions.
    #[must_use]
    pub fn of<'a>(contributions: impl IntoIterator<Item = &'a Contribution>) -> Self {
        let mut index = Self::default();
        for contribution in contributions {
            index.add(contribution);
        }
        index
    }
}

/// The cache of contributions, by catalog file name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Cache {
    /// [`INDEX_VERSION`].
    pub version: u32,
    /// The fingerprint scheme the contributions were read for.
    pub scheme: u32,
    /// The fingerprint vocabulary the contributions were read for.
    #[serde(default)]
    pub vocabulary: u32,
    /// The tool version that wrote it: contributions are re-read when it changes.
    pub tool: String,
    /// The contributions, by file name under `catalog/`.
    pub files: BTreeMap<String, Contribution>,
}

/// The index of a fleet, and what refreshing it read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refreshed {
    /// The cache, as written.
    pub cache: Cache,
    /// The index.
    pub index: PatternIndex,
    /// Catalog files parsed because their content was not in the cache.
    pub parsed: Vec<String>,
    /// Catalog files whose contribution came from the cache.
    pub reused: usize,
    /// Why the cache was not used, when it was not.
    pub rebuilt: Option<String>,
    /// Catalog files of another scheme or vocabulary whose workbooks were profiled again in this
    /// refresh (those profiled in an earlier one come from the cache).
    pub reprofiled: Vec<String>,
}

impl Refreshed {
    /// Catalog files of another scheme or vocabulary that the index holds as their workbooks
    /// profiled again by this tool.
    #[must_use]
    pub fn reprofiled_total(&self) -> usize {
        self.cache
            .files
            .values()
            .filter(|c| c.stale.as_ref().is_some_and(|s| s.reprofiled))
            .count()
    }

    /// Catalog files of another scheme or vocabulary (or without fingerprints) that contribute
    /// nothing: set aside, each with its reason in `skipped`.
    #[must_use]
    pub fn set_aside(&self) -> Vec<&str> {
        self.cache
            .files
            .iter()
            .filter(|(_, c)| c.stale.as_ref().is_some_and(|s| !s.reprofiled))
            .map(|(name, _)| name.as_str())
            .collect()
    }
}

/// The default place of a fleet's index cache: inside its git directory, so it is never
/// committed; `None` when the fleet directory is not a git checkout.
#[must_use]
pub fn default_cache(fleet: &Path) -> Option<PathBuf> {
    let git = fleet.join(".git");
    git.is_dir()
        .then(|| git.join("rayfin-migrate").join("pattern-index.json"))
}

/// Above this many catalog files the cache is kept as one file per contribution, named by the
/// catalog file's content digest, under `<cache>.d/` ([`refresh`]): a refresh after one entry
/// changed then writes one small file instead of the whole cache.
pub const SPLIT_AT: usize = 2_000;

/// The header of a cache kept as one file per contribution.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SplitMeta {
    version: u32,
    scheme: u32,
    #[serde(default)]
    vocabulary: u32,
    tool: String,
}

/// The directory of a cache kept as one file per contribution.
#[must_use]
pub fn split_dir(cache: &Path) -> PathBuf {
    cache.with_extension("d")
}

/// Brings the index of the catalog under `fleet/catalog/` up to date, reading only the files
/// whose content is not in the cache at `cache` (when given), and writes the cache back.
///
/// Up to [`SPLIT_AT`] catalog files the cache is the one JSON file `cache`; above, it is the
/// directory [`split_dir`] with one file per contribution, keyed by the catalog file's content,
/// and only new contributions are written (and those no longer used removed). Either is rebuilt
/// from scratch when it was written by another tool version, fingerprint scheme or vocabulary.
///
/// An entry whose fingerprints are of another scheme or vocabulary contributes nothing: it is
/// set aside ([`Refreshed::set_aside`]); [`refresh_with`] profiles its workbook again instead.
///
/// # Errors
///
/// When the catalog cannot be listed or read, or the cache cannot be written.
pub fn refresh(fleet: &Path, cache: Option<&Path>) -> Result<Refreshed, Error> {
    refresh_at(fleet, cache, None, SPLIT_AT)
}

/// [`refresh`], profiling again the workbook of every entry of another scheme or vocabulary
/// that `reprofile` finds (by the content digest the entry records), so that it contributes
/// this tool's fingerprints. The catalog files are not changed: the profile is kept in the cache,
/// keyed on the entry's content, until the tool or the vocabulary changes again. An entry whose
/// workbook is not found, or cannot be profiled, is set aside and says why.
///
/// # Errors
///
/// As [`refresh`].
pub fn refresh_with(
    fleet: &Path,
    cache: Option<&Path>,
    reprofile: &Reprofile<'_>,
) -> Result<Refreshed, Error> {
    refresh_at(fleet, cache, Some(reprofile), SPLIT_AT)
}

fn refresh_at(
    fleet: &Path,
    cache: Option<&Path>,
    reprofile: Option<&Reprofile<'_>>,
    split_at: usize,
) -> Result<Refreshed, Error> {
    let dir = fleet.join("catalog");
    let names = if dir.is_dir() {
        util::files(&dir, &|name, is_dir| !is_dir && is_entry_file(name))?
    } else {
        Vec::new()
    };
    match cache {
        Some(path) if names.len() > split_at => refresh_split(&dir, names, path, reprofile),
        _ => refresh_single(&dir, names, cache, reprofile),
    }
}

fn empty_cache() -> Cache {
    Cache {
        version: INDEX_VERSION,
        scheme: fingerprint::SCHEME,
        vocabulary: fingerprint::VOCABULARY,
        tool: env!("CARGO_PKG_VERSION").to_owned(),
        files: BTreeMap::new(),
    }
}

/// A cached contribution set aside, when its workbook may now be found: read again.
fn retry(contribution: &Contribution, reprofile: Option<&Reprofile<'_>>) -> bool {
    reprofile.is_some()
        && contribution
            .stale
            .as_ref()
            .is_some_and(|s| !s.reprofiled && s.source.is_some())
}

/// The contribution of a catalog file read now, and whether its workbook was profiled again.
fn read(text: &str, reprofile: Option<&Reprofile<'_>>) -> (Contribution, bool) {
    let contribution = Contribution::of(text);
    match reprofile {
        Some(reprofile) if contribution.stale.is_some() => {
            let contribution = reprofile.apply(text, contribution);
            let again = contribution.stale.as_ref().is_some_and(|s| s.reprofiled);
            (contribution, again)
        }
        _ => (contribution, false),
    }
}

fn refresh_split(
    dir: &Path,
    names: Vec<String>,
    cache: &Path,
    reprofile: Option<&Reprofile<'_>>,
) -> Result<Refreshed, Error> {
    let store = split_dir(cache);
    let fresh_meta = SplitMeta {
        version: INDEX_VERSION,
        scheme: fingerprint::SCHEME,
        vocabulary: fingerprint::VOCABULARY,
        tool: env!("CARGO_PKG_VERSION").to_owned(),
    };
    let meta_path = store.join("meta.json");
    let rebuilt = match util::read_json::<SplitMeta>(&meta_path) {
        Ok(meta) if meta == fresh_meta => None,
        Ok(_) => {
            Some("the cache was written by another tool version, scheme or vocabulary".to_owned())
        }
        Err(_) if store.is_dir() => Some("the cache is not readable".to_owned()),
        Err(_) => Some("no cache yet".to_owned()),
    };
    if rebuilt.is_some() {
        util::remove_dir(&store)?;
    }
    let path_of = |sha256: &str| store.join(&sha256[..2]).join(format!("{sha256}.json"));
    let mut fresh = empty_cache();
    let mut parsed = Vec::new();
    let mut reprofiled = Vec::new();
    let mut reused = 0;
    let mut used = BTreeSet::new();
    for name in names {
        let text = util::read_text(&util::join(dir, &name))?;
        let sha256 = util::sha256(text.as_bytes());
        let file = path_of(&sha256);
        let cached = if rebuilt.is_none() && file.is_file() {
            util::read_json::<Contribution>(&file)
                .ok()
                .filter(|c| c.sha256 == sha256 && !retry(c, reprofile))
        } else {
            None
        };
        let contribution = if let Some(cached) = cached {
            reused += 1;
            cached
        } else {
            parsed.push(name.clone());
            let (contribution, again) = read(&text, reprofile);
            if again {
                reprofiled.push(name.clone());
            }
            util::write_json(&file, &contribution)?;
            contribution
        };
        used.insert(sha256);
        fresh.files.insert(name, contribution);
    }
    // Contributions of catalog files that changed or were removed.
    let kept = util::files(&store, &|name, is_dir| is_dir || name != "meta.json")?;
    for name in kept {
        let stale = name
            .rsplit('/')
            .next()
            .and_then(|file| file.strip_suffix(".json"))
            .is_none_or(|sha256| !used.contains(sha256));
        if stale {
            util::remove_file(&util::join(&store, &name))?;
        }
    }
    if rebuilt.is_some() {
        util::write_json(&meta_path, &fresh_meta)?;
    }
    // A single-file cache left from when the catalog was smaller is out of date from now on.
    util::remove_file(cache)?;
    let index = PatternIndex::of(fresh.files.values());
    Ok(Refreshed {
        cache: fresh,
        index,
        parsed,
        reused,
        rebuilt,
        reprofiled,
    })
}

fn refresh_single(
    dir: &Path,
    names: Vec<String>,
    cache: Option<&Path>,
    reprofile: Option<&Reprofile<'_>>,
) -> Result<Refreshed, Error> {
    let tool = env!("CARGO_PKG_VERSION").to_owned();
    let empty = empty_cache;
    let (old, rebuilt) = match cache {
        Some(path) if path.is_file() => match util::read_json::<Cache>(path) {
            Ok(old)
                if old.version == INDEX_VERSION
                    && old.scheme == fingerprint::SCHEME
                    && old.vocabulary == fingerprint::VOCABULARY
                    && old.tool == tool =>
            {
                (old, None)
            }
            Ok(_) => (
                empty(),
                Some(
                    "the cache was written by another tool version, scheme or vocabulary"
                        .to_owned(),
                ),
            ),
            Err(error) => (empty(), Some(format!("the cache is not readable: {error}"))),
        },
        Some(_) => (empty(), Some("no cache yet".to_owned())),
        None => (empty(), Some("no cache".to_owned())),
    };
    let mut fresh = empty();
    let mut parsed = Vec::new();
    let mut reprofiled = Vec::new();
    let mut reused = 0;
    for name in names {
        let text = util::read_text(&util::join(dir, &name))?;
        let sha256 = util::sha256(text.as_bytes());
        let contribution = match old.files.get(&name) {
            Some(cached) if cached.sha256 == sha256 && !retry(cached, reprofile) => {
                reused += 1;
                cached.clone()
            }
            _ => {
                parsed.push(name.clone());
                let (contribution, again) = read(&text, reprofile);
                if again {
                    reprofiled.push(name.clone());
                }
                contribution
            }
        };
        fresh.files.insert(name, contribution);
    }
    if let Some(path) = cache
        && (rebuilt.is_some() || !parsed.is_empty() || fresh.files.len() != old.files.len())
    {
        util::write_json(path, &fresh)?;
        // A split cache left from when the catalog was larger is out of date from now on.
        util::remove_dir(&split_dir(path))?;
    }
    let index = PatternIndex::of(fresh.files.values());
    Ok(Refreshed {
        cache: fresh,
        index,
        parsed,
        reused,
        rebuilt,
        reprofiled,
    })
}

/// Whether a file name under `catalog/` is an entry: `<slug>.yaml`, not in a subdirectory.
fn is_entry_file(name: &str) -> bool {
    !name.contains('/') && name.ends_with(".yaml")
}

/// The decisions kept in a fleet, by kind and fingerprint.
///
/// # Errors
///
/// When a decision file cannot be read: a person wrote it, so a mistake in it is reported
/// rather than ignored.
pub fn decisions(fleet: &Path) -> Result<BTreeMap<(PatternKind, String), PatternDecision>, Error> {
    let dir = util::join(fleet, DECISIONS_DIR);
    let mut out = BTreeMap::new();
    if !dir.is_dir() {
        return Ok(out);
    }
    for name in util::files(&dir, &|name, is_dir| !is_dir && is_entry_file(name))? {
        let path = util::join(&dir, &name);
        let text = util::read_text(&path)?;
        let decision: PatternDecision = yaml::from_str(&text).map_err(|error| {
            Error::Usage(format!(
                "{DECISIONS_DIR}/{name} is not a pattern decision: {error}"
            ))
        })?;
        if decision.file_name() != name {
            return Err(Error::Usage(format!(
                "{DECISIONS_DIR}/{name} holds the decision on {}: name it {}",
                decision.fingerprint,
                decision.file_name()
            )));
        }
        out.insert((decision.kind, decision.fingerprint.clone()), decision);
    }
    Ok(out)
}

/// Writes a decision into a fleet and returns its path, relative to the fleet.
///
/// # Errors
///
/// When the file cannot be written.
pub fn decide(fleet: &Path, decision: &PatternDecision) -> Result<String, Error> {
    let relative = format!("{DECISIONS_DIR}/{}", decision.file_name());
    let text = yaml::to_string(decision, DECISION_HEADER)
        .map_err(|error| Error::Step(format!("cannot write the decision: {error}")))?;
    util::write(&util::join(fleet, &relative), text)?;
    Ok(relative)
}

/// The size of a fingerprint's shared structure: the number of tokens in its canonical text
/// (a worksheet's features and field kinds; a calculation's operators, functions, placeholders
/// and literals; a layout's containers and leaves). Within a coarse cluster the backlog uses the
/// number of structural features every instance shares instead ([`Cluster::size`]).
#[must_use]
pub fn size(kind: PatternKind, text: &str) -> usize {
    match kind {
        PatternKind::Calc => {
            let mut count = 0;
            let mut in_word = false;
            for c in text.chars() {
                let word = c.is_alphanumeric() || c == '_' || c == '.';
                if word {
                    if !in_word {
                        count += 1;
                    }
                } else if !c.is_whitespace() {
                    count += 1;
                }
                in_word = word;
            }
            count
        }
        PatternKind::Workbook => 1,
        _ => text
            .split([';', ',', '[', ']', '(', ')', '{', '}', '+', ' '])
            .filter(|t| !t.is_empty() && !t.ends_with('='))
            .count(),
    }
}

/// A worksheet's structural text as its features, `key=value` by key.
#[must_use]
pub fn features(text: &str) -> BTreeMap<&str, &str> {
    text.split("; ")
        .filter_map(|feature| feature.split_once('='))
        .collect()
}

/// What is constant and what varies across the instances of a coarse cluster, read from their
/// structural fingerprints.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Variation {
    /// The features every instance has, with the same value: the shared structure.
    pub constant: BTreeMap<String, String>,
    /// The features that differ, with how many instances have each value (`-` for an instance
    /// without the feature): a component's props.
    pub varies: BTreeMap<String, BTreeMap<String, usize>>,
}

impl Variation {
    /// The variation of the given structural texts.
    #[must_use]
    pub fn of<'a>(texts: impl IntoIterator<Item = &'a str>) -> Self {
        let maps: Vec<BTreeMap<&str, &str>> = texts.into_iter().map(features).collect();
        let keys: BTreeSet<&str> = maps.iter().flat_map(|m| m.keys().copied()).collect();
        let mut out = Self::default();
        for key in keys {
            let mut values: BTreeMap<String, usize> = BTreeMap::new();
            for map in &maps {
                *values
                    .entry(
                        map.get(key)
                            .map_or_else(|| "-".to_owned(), |v| (*v).to_owned()),
                    )
                    .or_default() += 1;
            }
            if let (1, Some(value)) = (values.len(), values.keys().next())
                && value != "-"
            {
                out.constant.insert(key.to_owned(), value.clone());
            } else {
                out.varies.insert(key.to_owned(), values);
            }
        }
        out
    }
}

/// A cluster of two or more instances of one fingerprint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Cluster {
    /// What the fingerprint describes.
    pub kind: PatternKind,
    /// The fingerprint.
    pub fingerprint: String,
    /// Its canonical text.
    pub text: String,
    /// The number of instances.
    pub instances: usize,
    /// The number of distinct apps they are in.
    pub apps: usize,
    /// The size of the shared structure: the constant features of a coarse cluster, else
    /// [`size`].
    pub size: usize,
    /// instances × apps × size.
    pub score: usize,
    /// When a deferred decision has lapsed, the count it was deferred until.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deferred_until: Option<usize>,
    /// For a coarse cluster: what its instances share and what varies.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub variation: Option<Variation>,
    /// The structural clusters a coarse cluster's instances fall into, by size.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub structural: Vec<usize>,
    /// The library composites that already draw instances, with their counts.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub drawn: BTreeMap<String, usize>,
    /// The instances.
    pub members: Vec<Instance>,
}

/// A cluster that was decided and is not proposed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Decided {
    /// The cluster as it stands now.
    pub cluster: Cluster,
    /// The decision.
    pub decision: PatternDecision,
    /// For a promotion: the instances its component draws.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub adopted: Option<usize>,
    /// For a promotion: the instances not drawn by it yet (apps generated before the component,
    /// or profiled only), which take it on their next generation.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub to_adopt: Vec<Instance>,
}

/// Repetition at one kind of fingerprint, the measures of E12.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KindSummary {
    /// Items fingerprinted.
    pub items: usize,
    /// Distinct fingerprints.
    pub distinct: usize,
    /// Items that share their fingerprint with another item.
    pub shared: usize,
    /// Fingerprints seen in two or more apps.
    pub cross_app: usize,
    /// Items covered by the ten largest clusters.
    pub top10: usize,
}

/// The kinds two apps are compared on: what they draw, compute and read, and how they lay it
/// out. Workbook content is not among them (equal content is a duplicate), nor style (a corporate
/// palette or font says nothing about the report).
const SIMILARITY_KINDS: [PatternKind; 5] = [
    PatternKind::Structural,
    PatternKind::Calc,
    PatternKind::DataSource,
    PatternKind::Dashboard,
    PatternKind::ZoneGroup,
];

/// Calculation templates smaller than this (`AVG(N)`, a string literal) are shared by unrelated
/// workbooks and are not evidence that two apps are alike.
const MIN_CALC_SIZE: usize = 5;

/// Two apps that share fingerprints of what they draw, compute, read and lay out: a workbook
/// copied and edited, or two reports on one data source.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Similar {
    /// One app.
    pub a: String,
    /// The other.
    pub b: String,
    /// Distinct fingerprints both have, of the kinds compared.
    pub shared: usize,
    /// Distinct fingerprints either has.
    pub union: usize,
    /// shared / union, in percent, rounded down.
    pub percent: usize,
}

/// The ranked backlog of promotion candidates.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Backlog {
    /// Repetition per kind.
    pub summary: BTreeMap<PatternKind, KindSummary>,
    /// Undecided clusters, best first.
    pub candidates: Vec<Cluster>,
    /// Clusters whose decision holds.
    pub decided: Vec<Decided>,
    /// Decisions on fingerprints no longer repeated in the fleet.
    pub orphaned: Vec<PatternDecision>,
    /// Workbooks in the catalog more than once (one content under two entries).
    pub duplicates: Vec<Cluster>,
    /// Pairs of apps by the share of their worksheet structures they have in common, most
    /// similar first.
    pub similar: Vec<Similar>,
}

/// A fingerprint held by more apps than this does not propose pairs to [`similar`]: shared by
/// that many, it says little about any two of them, and at a fleet's size its pairs would be
/// most of all pairs. It still counts in the share of every pair proposed by a rarer one.
pub const COMMON_APPS: usize = 50;

/// The pairs of apps that share structural fingerprints, most similar first.
///
/// Pairs are proposed by the fingerprints held by at most [`COMMON_APPS`] apps, and their shares
/// counted over every fingerprint: exact for a fleet of up to that many apps, and at a larger
/// one, two apps whose only shared fingerprints are each held by more apps are not listed.
#[must_use]
pub fn similar(index: &PatternIndex) -> Vec<Similar> {
    let mut by_app: BTreeMap<&str, BTreeSet<(PatternKind, &str)>> = BTreeMap::new();
    for kind in SIMILARITY_KINDS {
        for (fingerprint, pattern) in index.patterns.get(&kind).into_iter().flatten() {
            if kind == PatternKind::Calc && size(kind, &pattern.text) < MIN_CALC_SIZE {
                continue;
            }
            for instance in &pattern.instances {
                by_app
                    .entry(instance.app.as_str())
                    .or_default()
                    .insert((kind, fingerprint.as_str()));
            }
        }
    }
    let apps: Vec<&str> = by_app.keys().copied().collect();
    // Each app's fingerprints as sorted numbers, and each fingerprint's apps.
    let mut numbers: BTreeMap<(PatternKind, &str), usize> = BTreeMap::new();
    let mut holders: Vec<Vec<usize>> = Vec::new();
    let mut sets: Vec<Vec<usize>> = Vec::with_capacity(apps.len());
    for (app, prints) in by_app.values().enumerate() {
        let mut set: Vec<usize> = prints
            .iter()
            .map(|print| {
                let next = numbers.len();
                let number = *numbers.entry(*print).or_insert(next);
                if number == holders.len() {
                    holders.push(Vec::new());
                }
                holders[number].push(app);
                number
            })
            .collect();
        set.sort_unstable();
        sets.push(set);
    }
    // For each app, the later apps that share a fingerprint held by few, each compared once.
    let mut out: Vec<Similar> = Vec::new();
    let mut seen = vec![usize::MAX; apps.len()];
    for (a, set) in sets.iter().enumerate() {
        for number in set {
            let holders = &holders[*number];
            if holders.len() > COMMON_APPS {
                continue;
            }
            for b in holders.iter().copied().filter(|b| *b > a) {
                if seen[b] == a {
                    continue;
                }
                seen[b] = a;
                let shared = intersection(set, &sets[b]);
                let union = set.len() + sets[b].len() - shared;
                out.push(Similar {
                    a: apps[a].to_owned(),
                    b: apps[b].to_owned(),
                    shared,
                    union,
                    percent: shared * 100 / union,
                });
            }
        }
    }
    out.sort_by(|x, y| {
        y.percent
            .cmp(&x.percent)
            .then(y.shared.cmp(&x.shared))
            .then((&x.a, &x.b).cmp(&(&y.a, &y.b)))
    });
    out
}

/// The size of the intersection of two sorted lists without repeats.
fn intersection(a: &[usize], b: &[usize]) -> usize {
    let (mut i, mut j, mut n) = (0, 0, 0);
    while i < a.len() && j < b.len() {
        match a[i].cmp(&b[j]) {
            std::cmp::Ordering::Less => i += 1,
            std::cmp::Ordering::Greater => j += 1,
            std::cmp::Ordering::Equal => {
                n += 1;
                i += 1;
                j += 1;
            }
        }
    }
    n
}

/// Ranks the clusters of an index (architecture section 11, step 3): by instances × distinct
/// apps × size of the shared structure, then by kind and fingerprint, so the order is total.
#[must_use]
pub fn backlog(
    index: &PatternIndex,
    decisions: &BTreeMap<(PatternKind, String), PatternDecision>,
) -> Backlog {
    let mut summary = BTreeMap::new();
    let mut candidates = Vec::new();
    let mut decided = Vec::new();
    let mut duplicates = Vec::new();
    let mut seen = BTreeSet::new();
    let structural: BTreeMap<(&str, &str), (&str, usize)> = index
        .patterns
        .get(&PatternKind::Structural)
        .into_iter()
        .flatten()
        .flat_map(|(fingerprint, p)| {
            p.instances.iter().map(move |i| {
                (
                    (i.app.as_str(), i.item.as_str()),
                    (fingerprint.as_str(), p.instances.len()),
                )
            })
        })
        .collect();
    let texts: BTreeMap<&str, &str> = index
        .patterns
        .get(&PatternKind::Structural)
        .into_iter()
        .flatten()
        .map(|(f, p)| (f.as_str(), p.text.as_str()))
        .collect();
    for (kind, patterns) in &index.patterns {
        let mut sizes: Vec<usize> = patterns.values().map(|p| p.instances.len()).collect();
        sizes.sort_unstable_by(|a, b| b.cmp(a));
        let apps = |p: &Pattern| {
            p.instances
                .iter()
                .map(|i| &i.app)
                .collect::<BTreeSet<_>>()
                .len()
        };
        summary.insert(
            *kind,
            KindSummary {
                items: sizes.iter().sum(),
                distinct: patterns.len(),
                shared: sizes.iter().filter(|n| **n > 1).sum(),
                cross_app: patterns.values().filter(|p| apps(p) > 1).count(),
                top10: sizes.iter().take(10).sum(),
            },
        );
        for (fingerprint, pattern) in patterns {
            let instances = pattern.instances.len();
            if instances < 2 {
                continue;
            }
            let app_count = apps(pattern);
            let mut size = size(*kind, &pattern.text);
            let mut variation = None;
            let mut structural_sizes = Vec::new();
            if *kind == PatternKind::Coarse {
                let mut of: BTreeMap<&str, usize> = BTreeMap::new();
                let mut members_texts = Vec::new();
                for instance in &pattern.instances {
                    if let Some((f, n)) =
                        structural.get(&(instance.app.as_str(), instance.item.as_str()))
                    {
                        of.insert(f, *n);
                        if let Some(text) = texts.get(f) {
                            members_texts.push(*text);
                        }
                    }
                }
                let found = Variation::of(members_texts);
                size = found.constant.len().max(1);
                variation = Some(found);
                structural_sizes = of.into_values().collect();
                structural_sizes.sort_unstable_by(|a, b| b.cmp(a));
            }
            let mut drawn: BTreeMap<String, usize> = BTreeMap::new();
            for component in pattern
                .instances
                .iter()
                .filter_map(|i| i.component.as_ref())
            {
                *drawn.entry(component.clone()).or_default() += 1;
            }
            let mut cluster = Cluster {
                kind: *kind,
                fingerprint: fingerprint.clone(),
                text: pattern.text.clone(),
                instances,
                apps: app_count,
                size,
                score: instances * app_count * size,
                deferred_until: None,
                variation,
                structural: structural_sizes,
                drawn,
                members: pattern.instances.clone(),
            };
            if *kind == PatternKind::Workbook {
                duplicates.push(cluster);
                continue;
            }
            let key = (*kind, fingerprint.clone());
            match decisions.get(&key) {
                Some(decision) if decision.holds(instances) => {
                    seen.insert(key);
                    let (adopted, to_adopt) = match &decision.decision {
                        rfm_ir::catalog::Decision::Promoted { component, .. } => {
                            let (on, off): (Vec<&Instance>, Vec<&Instance>) = cluster
                                .members
                                .iter()
                                .partition(|i| i.component.as_ref() == Some(component));
                            (Some(on.len()), off.into_iter().cloned().collect())
                        }
                        _ => (None, Vec::new()),
                    };
                    decided.push(Decided {
                        cluster,
                        decision: decision.clone(),
                        adopted,
                        to_adopt,
                    });
                }
                Some(decision) => {
                    seen.insert(key);
                    if let rfm_ir::catalog::Decision::Deferred { until } = decision.decision {
                        cluster.deferred_until = Some(until);
                    }
                    candidates.push(cluster);
                }
                None => candidates.push(cluster),
            }
        }
    }
    // A decision on a fingerprint now seen once is not orphaned: a promoted pattern with one
    // instance left is still served by its component.
    for (kind, patterns) in &index.patterns {
        for (fingerprint, pattern) in patterns {
            let key = (*kind, fingerprint.clone());
            if pattern.instances.len() == 1
                && let Some(decision) = decisions.get(&key)
                && decision.holds(1)
            {
                seen.insert(key);
                let instance = &pattern.instances[0];
                let (adopted, to_adopt) = match &decision.decision {
                    rfm_ir::catalog::Decision::Promoted { component, .. } => {
                        if instance.component.as_ref() == Some(component) {
                            (Some(1), Vec::new())
                        } else {
                            (Some(0), vec![instance.clone()])
                        }
                    }
                    _ => (None, Vec::new()),
                };
                decided.push(Decided {
                    cluster: Cluster {
                        kind: *kind,
                        fingerprint: fingerprint.clone(),
                        text: pattern.text.clone(),
                        instances: 1,
                        apps: 1,
                        size: size(*kind, &pattern.text),
                        score: 0,
                        deferred_until: None,
                        variation: None,
                        structural: Vec::new(),
                        drawn: BTreeMap::new(),
                        members: pattern.instances.clone(),
                    },
                    decision: decision.clone(),
                    adopted,
                    to_adopt,
                });
            }
        }
    }
    candidates.sort_by(|a, b| {
        b.score
            .cmp(&a.score)
            .then(a.kind.cmp(&b.kind))
            .then(a.fingerprint.cmp(&b.fingerprint))
    });
    let orphaned = decisions
        .iter()
        .filter(|(key, _)| !seen.contains(*key))
        .map(|(_, d)| d.clone())
        .collect();
    Backlog {
        summary,
        candidates,
        decided,
        orphaned,
        duplicates,
        similar: similar(index),
    }
}
/// The catalog entry of a workbook fingerprinted offline: no capture, no app, no landing. Its
/// state is `profiled`. The worksheets are those the generated app would show (the sheets the
/// dashboards place, or every worksheet when there is no dashboard), as in a run.
///
/// # Errors
///
/// When the workbook cannot be read or planned.
pub fn profile(workbook: &Path, tool: ToolIdentity) -> Result<CatalogEntry, Error> {
    let prepared = rfm_assemble::stages::prepare(workbook, None)
        .map_err(|error| Error::Step(format!("cannot fingerprint the workbook: {error}")))?;
    let input = rfm_assemble::build(&prepared.inputs(None));
    let prints = fingerprint::app(&prepared, &input);
    let content = prepared
        .workbook
        .source
        .content_sha256
        .clone()
        .ok_or_else(|| Error::Step("the workbook's content digest is not known".into()))?;
    Ok(catalog::profiled(
        &input.app.package,
        &input.app.title,
        &util::file_name(workbook),
        &content,
        tool,
        &prints,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rfm_ir::catalog::{
        CATALOG_VERSION, CalcFingerprint, CatalogSource, DECISION_VERSION, Decision, Fingerprints,
        Generation, LifecycleState, Verdict, WorksheetFingerprint,
    };

    fn entry(slug: &str, sheets: &[(&str, &str, &str)], calcs: &[(&str, &str)]) -> String {
        drawn(slug, slug, sheets, calcs, None)
    }

    /// An entry of `slug` read from the workbook `content`, its sheets drawn by `component`.
    fn drawn(
        slug: &str,
        content: &str,
        sheets: &[(&str, &str, &str)],
        calcs: &[(&str, &str)],
        component: Option<&str>,
    ) -> String {
        CatalogEntry {
            version: CATALOG_VERSION,
            upgraded: None,
            slug: slug.to_owned(),
            title: slug.to_owned(),
            state: LifecycleState::Profiled,
            verdict: Verdict::NotRun,
            source: CatalogSource {
                workbook: format!("{slug}.twbx"),
                content_sha256: Some(util::sha256(content.as_bytes())),
                file_sha256: None,
                view: None,
            },
            generation: Generation {
                tool: ToolIdentity {
                    version: "0".to_owned(),
                    commit: "0".to_owned(),
                },
                library: None,
                baseline: None,
                merge: None,
            },
            data: None,
            gates: Vec::new(),
            not_evaluated: Vec::new(),
            support: None,
            fingerprints: Fingerprints {
                scheme: fingerprint::SCHEME,
                vocabulary: fingerprint::VOCABULARY,
                worksheets: sheets
                    .iter()
                    .map(|(name, structural, coarse)| WorksheetFingerprint {
                        worksheet: (*name).to_owned(),
                        structural: util::sha256(structural.as_bytes())[..16].to_owned(),
                        structural_text: (*structural).to_owned(),
                        coarse: util::sha256(coarse.as_bytes())[..16].to_owned(),
                        coarse_text: (*coarse).to_owned(),
                        component: component.map(str::to_owned),
                    })
                    .collect(),
                calcs: calcs
                    .iter()
                    .map(|(name, template)| CalcFingerprint {
                        calc: (*name).to_owned(),
                        template: util::sha256(template.as_bytes())[..16].to_owned(),
                        template_text: (*template).to_owned(),
                    })
                    .collect(),
                patterns: Vec::new(),
            },
        }
        .to_yaml()
        .unwrap()
    }

    const CARD: &str = "title=plain; rows=[]; cols=[]; layers=1; L0.mark=text; L0.label=c:mea:num";
    const CARD_STYLED: &str =
        "title=styled; rows=[]; cols=[]; layers=1; L0.mark=text; L0.label=c:mea:num+c:mea:num";
    const CARD_COARSE: &str = "rows=[]; cols=[]; marks=text; channels=-";
    const BARS: &str = "title=plain; rows=[d:dim:str]; cols=[c:mea:num]; layers=1; L0.mark=bar";
    const BARS_COARSE: &str = "rows=[d]; cols=[m]; marks=bar; channels=-";
    const RATIO: &str = "SUM(F1) / SUM(F2)";

    fn fleet() -> Vec<(String, String)> {
        vec![
            (
                "a.yaml".to_owned(),
                entry(
                    "a",
                    &[
                        ("Sales", CARD, CARD_COARSE),
                        ("By region", BARS, BARS_COARSE),
                    ],
                    &[("Margin", RATIO)],
                ),
            ),
            (
                "b.yaml".to_owned(),
                entry(
                    "b",
                    &[("Profit", CARD, CARD_COARSE)],
                    &[("Ratio", RATIO), ("Other", "F1 + N")],
                ),
            ),
            (
                "c.yaml".to_owned(),
                entry(
                    "c",
                    &[("Count", CARD, CARD_COARSE), ("Bars", BARS, BARS_COARSE)],
                    &[],
                ),
            ),
        ]
    }

    fn contributions(files: &[(String, String)]) -> Vec<Contribution> {
        files
            .iter()
            .map(|(_, text)| Contribution::of(text))
            .collect()
    }

    #[test]
    fn indexing_one_at_a_time_in_any_order_equals_indexing_together() {
        let all = contributions(&fleet());
        let together = PatternIndex::of(&all);
        for order in [[0, 1, 2], [2, 1, 0], [1, 2, 0], [2, 0, 1]] {
            let mut one_by_one = PatternIndex::default();
            for i in order {
                one_by_one.add(&all[i]);
            }
            assert_eq!(one_by_one, together);
        }
        let card =
            &together.patterns[&PatternKind::Structural][&util::sha256(CARD.as_bytes())[..16]];
        assert_eq!(card.instances.len(), 3);
        assert_eq!(card.text, CARD);
    }

    #[test]
    fn a_refresh_reads_only_what_changed_and_equals_a_rebuild() {
        let dir = tempfile::tempdir().unwrap();
        for (name, text) in fleet() {
            util::write(&dir.path().join("catalog").join(name), text).unwrap();
        }
        let cache = dir.path().join("cache.json");
        let first = refresh(dir.path(), Some(&cache)).unwrap();
        assert_eq!(first.parsed.len(), 3);
        assert_eq!(first.rebuilt.as_deref(), Some("no cache yet"));

        let again = refresh(dir.path(), Some(&cache)).unwrap();
        assert!(again.parsed.is_empty());
        assert_eq!(again.reused, 3);
        assert_eq!(again.index, first.index);

        util::write(
            &dir.path().join("catalog/b.yaml"),
            entry("b", &[("Profit", BARS, BARS_COARSE)], &[]),
        )
        .unwrap();
        util::remove_file(&dir.path().join("catalog/c.yaml")).unwrap();
        let changed = refresh(dir.path(), Some(&cache)).unwrap();
        assert_eq!(changed.parsed, ["b.yaml"]);
        assert_eq!(changed.reused, 1);
        let rebuild = refresh(dir.path(), None).unwrap();
        assert_eq!(changed.index, rebuild.index);
        assert_eq!(changed.cache, rebuild.cache);
    }

    #[test]
    fn a_split_cache_reads_and_writes_only_what_changed_and_equals_a_rebuild() {
        let dir = tempfile::tempdir().unwrap();
        for (name, text) in fleet() {
            util::write(&dir.path().join("catalog").join(name), text).unwrap();
        }
        let cache = dir.path().join("cache.json");
        // Below the threshold first: one file; above it, the split store replaces it.
        refresh_at(dir.path(), Some(&cache), None, 5).unwrap();
        assert!(cache.is_file());
        let first = refresh_at(dir.path(), Some(&cache), None, 2).unwrap();
        assert_eq!(first.parsed.len(), 3);
        assert!(!cache.is_file());
        let store = split_dir(&cache);
        let stored = |store: &Path| util::files(store, &|_, _| true).unwrap();
        assert_eq!(
            stored(&store).len(),
            4,
            "three contributions and the header"
        );

        let again = refresh_at(dir.path(), Some(&cache), None, 2).unwrap();
        assert!(again.parsed.is_empty());
        assert_eq!((again.reused, again.rebuilt), (3, None));
        assert_eq!(again.index, first.index);

        util::write(
            &dir.path().join("catalog/b.yaml"),
            entry("b", &[("Profit", BARS, BARS_COARSE)], &[]),
        )
        .unwrap();
        let changed = refresh_at(dir.path(), Some(&cache), None, 2).unwrap();
        assert_eq!(changed.parsed, ["b.yaml"]);
        assert_eq!(
            stored(&store).len(),
            4,
            "the old contribution of b is removed"
        );
        let rebuild = refresh(dir.path(), None).unwrap();
        assert_eq!(changed.index, rebuild.index);
        assert_eq!(changed.cache, rebuild.cache);

        // Back below the threshold, the single file again and no store.
        refresh_at(dir.path(), Some(&cache), None, 5).unwrap();
        assert!(cache.is_file() && !store.exists());
    }

    #[test]
    fn similar_pairs_are_those_of_all_pairs_and_common_prints_propose_none() {
        // Every app holds one print shared by all, and pairs share a rarer one.
        let mut files = Vec::new();
        let apps = COMMON_APPS + 2;
        for i in 0..apps {
            let pair = format!("title=pair{}; rows=[]; L0.mark=bar", i / 2);
            files.push((
                format!("a{i:03}.yaml"),
                entry(
                    &format!("a{i:03}"),
                    &[("Common", CARD, CARD_COARSE), ("Pair", &pair, BARS_COARSE)],
                    &[],
                ),
            ));
        }
        let index = PatternIndex::of(&contributions(&files));
        let found = similar(&index);
        assert_eq!(found.len(), apps / 2, "only the pairs, not every two apps");
        assert!(
            found
                .iter()
                .all(|s| (s.shared, s.union, s.percent) == (2, 2, 100))
        );

        // At or under the cap, the same as comparing every two apps.
        let small = PatternIndex::of(&contributions(&fleet()));
        let found = similar(&small);
        let pairs: Vec<(&str, &str, usize)> = found
            .iter()
            .map(|s| (s.a.as_str(), s.b.as_str(), s.shared))
            .collect();
        assert_eq!(pairs.len(), 3);
        assert!(pairs.contains(&("a", "c", 2)));
    }

    #[test]
    fn a_file_that_is_not_an_entry_is_reported_not_dropped() {
        let contribution = Contribution::of("not: [yaml");
        assert!(contribution.skipped.unwrap().starts_with("not readable"));
        let other = Contribution::against(
            &entry("x", &[("S", CARD, CARD_COARSE)], &[]),
            99,
            fingerprint::VOCABULARY,
        );
        assert!(
            other
                .skipped
                .unwrap()
                .contains(&format!("scheme {}", fingerprint::SCHEME))
        );
    }

    /// An entry of `slug` as a tool of vocabulary 0 wrote it, read from the workbook `content`,
    /// its first sheet drawn by `ValueCard`.
    fn unversioned(slug: &str, content: &str) -> String {
        let text = drawn(
            slug,
            content,
            &[("Old", BARS, BARS_COARSE)],
            &[],
            Some("ValueCard"),
        );
        let mut entry = parse_entry(&text).unwrap().into_entry();
        entry.fingerprints.vocabulary = 0;
        entry.to_yaml().unwrap()
    }

    #[test]
    fn an_entry_of_another_vocabulary_is_set_aside_or_profiled_again_from_its_workbook() {
        let dir = tempfile::tempdir().unwrap();
        let fleet = dir.path().join("fleet");
        util::write(
            &fleet.join("catalog/a.yaml"),
            entry("a", &[("Sales", CARD, CARD_COARSE)], &[]),
        )
        .unwrap();
        util::write(
            &fleet.join("catalog/old.yaml"),
            unversioned("old", "old workbook"),
        )
        .unwrap();
        util::write(
            &fleet.join("catalog/gone.yaml"),
            unversioned("gone", "gone workbook"),
        )
        .unwrap();
        let cache = dir.path().join("cache.json");

        // Without the workbooks: both old entries contribute nothing, and say so.
        let aside = refresh(&fleet, Some(&cache)).unwrap();
        assert_eq!(aside.set_aside(), ["gone.yaml", "old.yaml"]);
        let reason = aside.cache.files["old.yaml"].skipped.clone().unwrap();
        assert!(
            reason.contains("vocabulary 0") && reason.contains("set aside"),
            "{reason}"
        );
        assert!(aside.index.patterns[&PatternKind::Structural].len() == 1);

        // With them: the one whose workbook is there is profiled again, the composite kept.
        let books = dir.path().join("books");
        util::write(&books.join("nested/old.twb"), "old workbook").unwrap();
        let calls = std::cell::Cell::new(0);
        let profiler = |path: &Path| {
            calls.set(calls.get() + 1);
            assert!(path.ends_with("old.twb"));
            let text = entry("old", &[("Old", CARD, CARD_COARSE)], &[]);
            Ok::<_, String>(parse_entry(&text).unwrap().into_entry().fingerprints)
        };
        let reprofile = Reprofile::new(&books, &profiler);
        let again = refresh_with(&fleet, Some(&cache), &reprofile).unwrap();
        assert_eq!(again.reprofiled, ["old.yaml"]);
        assert_eq!(again.set_aside(), ["gone.yaml"]);
        assert!(
            again.cache.files["gone.yaml"]
                .skipped
                .as_deref()
                .unwrap()
                .contains("not among the workbooks given")
        );
        let card =
            &again.index.patterns[&PatternKind::Structural][&util::sha256(CARD.as_bytes())[..16]];
        assert_eq!(card.instances.len(), 2);
        assert!(
            card.instances
                .iter()
                .any(|i| i.app == "old" && i.component.as_deref() == Some("ValueCard"))
        );
        assert!(
            !again.index.patterns[&PatternKind::Structural]
                .contains_key(&util::sha256(BARS.as_bytes())[..16]),
            "the old texts are not compared with the new"
        );
        assert_eq!(calls.get(), 1);

        // The profile is kept in the cache: not made again, even without the workbooks.
        let cached = refresh_with(&fleet, Some(&cache), &reprofile).unwrap();
        assert!(cached.reprofiled.is_empty());
        assert_eq!(cached.reprofiled_total(), 1);
        assert_eq!(calls.get(), 1);
        let without = refresh(&fleet, Some(&cache)).unwrap();
        assert_eq!(without.index, again.index);
    }

    #[test]
    fn clusters_rank_by_instances_apps_and_size_and_decided_ones_are_not_proposed() {
        let index = PatternIndex::of(&contributions(&fleet()));
        let none = BTreeMap::new();
        let all = backlog(&index, &none);
        let structural = &all.summary[&PatternKind::Structural];
        assert_eq!(
            (structural.items, structural.distinct, structural.shared),
            (5, 2, 5)
        );
        assert_eq!(all.summary[&PatternKind::Calc].cross_app, 1);
        // The card: 3 instances in 3 apps; the bars: 2 in 2 but larger.
        let first = &all.candidates[0];
        assert!(all.candidates.windows(2).all(|w| w[0].score >= w[1].score));
        assert_eq!(first.score, first.instances * first.apps * first.size);
        assert!(all.candidates.iter().all(|c| c.instances >= 2));

        let card = util::sha256(CARD.as_bytes())[..16].to_owned();
        let decided = |decision: Decision| {
            BTreeMap::from([(
                (PatternKind::Structural, card.clone()),
                PatternDecision {
                    version: DECISION_VERSION,
                    kind: PatternKind::Structural,
                    fingerprint: card.clone(),
                    decision,
                    note: None,
                },
            )])
        };
        let rejected = backlog(
            &index,
            &decided(Decision::Rejected {
                reason: "too small".to_owned(),
            }),
        );
        assert!(!rejected.candidates.iter().any(|c| c.fingerprint == card));
        assert_eq!(rejected.decided.len(), 1);

        let deferred = backlog(&index, &decided(Decision::Deferred { until: 4 }));
        assert!(!deferred.candidates.iter().any(|c| c.fingerprint == card));
        let lapsed = backlog(&index, &decided(Decision::Deferred { until: 3 }));
        let back = lapsed
            .candidates
            .iter()
            .find(|c| c.fingerprint == card)
            .unwrap();
        assert_eq!(back.deferred_until, Some(3));
    }

    #[test]
    fn decisions_are_written_and_read_back() {
        let dir = tempfile::tempdir().unwrap();
        let decision = PatternDecision {
            version: DECISION_VERSION,
            kind: PatternKind::Calc,
            fingerprint: "0123456789abcdef".to_owned(),
            decision: Decision::Promoted {
                component: "ratio".to_owned(),
                version: "0.2.0".to_owned(),
            },
            note: Some("query helper".to_owned()),
        };
        let path = decide(dir.path(), &decision).unwrap();
        assert_eq!(path, "patterns/decisions/calc-0123456789abcdef.yaml");
        let read = decisions(dir.path()).unwrap();
        assert_eq!(read.values().next(), Some(&decision));

        util::write(
            &dir.path().join("patterns/decisions/wrong.yaml"),
            "version: 1\n",
        )
        .unwrap();
        assert!(decisions(dir.path()).is_err());
    }

    #[test]
    fn size_counts_the_shared_structure() {
        assert_eq!(size(PatternKind::Structural, BARS), 5);
        assert_eq!(size(PatternKind::Coarse, BARS_COARSE), 4);
        assert_eq!(size(PatternKind::Calc, RATIO), 9);
    }

    #[test]
    fn a_coarse_cluster_reports_what_varies_and_a_promotion_what_is_left_to_adopt() {
        let files = [
            drawn(
                "a",
                "a",
                &[("Sales", CARD, CARD_COARSE)],
                &[],
                Some("KpiCard"),
            ),
            drawn("b", "b", &[("Profit", CARD_STYLED, CARD_COARSE)], &[], None),
            // The same workbook again, under another slug.
            drawn("c", "a", &[("Count", CARD, CARD_COARSE)], &[], None),
        ];
        let index = PatternIndex::of(
            &files
                .iter()
                .map(|t| Contribution::of(t))
                .collect::<Vec<_>>(),
        );
        let all = backlog(&index, &BTreeMap::new());
        let coarse = all
            .candidates
            .iter()
            .find(|c| c.kind == PatternKind::Coarse)
            .unwrap();
        let variation = coarse.variation.as_ref().unwrap();
        assert_eq!(
            variation.constant.keys().collect::<Vec<_>>(),
            ["L0.mark", "cols", "layers", "rows"]
        );
        assert_eq!(
            variation.varies["title"],
            BTreeMap::from([("plain".to_owned(), 2), ("styled".to_owned(), 1)])
        );
        assert_eq!(coarse.size, 4);
        assert_eq!(coarse.structural, [2, 1]);
        assert_eq!(coarse.drawn, BTreeMap::from([("KpiCard".to_owned(), 1)]));
        assert_eq!(all.duplicates.len(), 1);
        assert_eq!(all.duplicates[0].apps, 2);
        assert_eq!(all.similar[0].percent, 100);
        assert!(
            all.candidates
                .iter()
                .all(|c| c.kind != PatternKind::Workbook)
        );

        let fingerprint = coarse.fingerprint.clone();
        let promoted = BTreeMap::from([(
            (PatternKind::Coarse, fingerprint.clone()),
            PatternDecision {
                version: DECISION_VERSION,
                kind: PatternKind::Coarse,
                fingerprint,
                decision: Decision::Promoted {
                    component: "KpiCard".to_owned(),
                    version: "0.3.0".to_owned(),
                },
                note: None,
            },
        )]);
        let after = backlog(&index, &promoted);
        assert!(
            after
                .candidates
                .iter()
                .all(|c| c.kind != PatternKind::Coarse)
        );
        let served = &after.decided[0];
        assert_eq!(served.adopted, Some(1));
        assert_eq!(
            served
                .to_adopt
                .iter()
                .map(|i| i.app.as_str())
                .collect::<Vec<_>>(),
            ["b", "c"]
        );
    }
}
