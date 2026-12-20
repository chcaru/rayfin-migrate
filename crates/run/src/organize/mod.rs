//! `rayfin-migrate fleet organize`: what is in a portfolio, offline (architecture section 12).
//!
//! Every workbook of an inventory is profiled in a process of its own with a time limit, into a
//! catalog entry (`profiled`) and the identity of its data; the catalog is indexed incrementally
//! as a fleet's is; and one report says what repeats (copies and near-copies), what shares data,
//! how much reuse to expect (the coverage curve) and in what order to migrate (waves, as
//! manifests `fleet run` accepts). No Fabric, no Tableau, no language model.

pub mod analyze;
pub mod page;
pub mod profile;
pub mod resample;

use std::collections::{BTreeMap, BTreeSet};
use std::io::Read as _;
use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

use rfm_ir::catalog::PatternKind;
use rfm_ir::gates::ToolIdentity;
use rfm_ir::organize::{INVENTORY_FILE, INVENTORY_VERSION, Inventory, InventoryWorkbook, Origin};
use serde::Serialize;
use sha2::{Digest as _, Sha256};

use self::analyze::{Book, Copies, Coverage, Family, NearPair, SharedData, Wave, WaveLimits};
use self::profile::{PROFILE_VERSION, Profile};
use crate::batch::Spawned;
use crate::index::{self, KindSummary, PatternIndex};
use crate::portfolio::ConstructCount;
use crate::{Error, util};

/// Version of the report's format.
pub const ORGANIZE_VERSION: u32 = 1;

/// The view address a wave's manifest gives a workbook whose inventory does not know its view:
/// `fleet run` needs one, and this one says plainly that it is missing.
pub const UNKNOWN_VIEW: &str = "https://unknown.invalid/";

/// What `organize` is asked to do.
#[derive(Debug, Clone)]
pub struct Options {
    /// The output directory: `profiles/`, `logs/`, `fleet/catalog/`, `index-cache.json`,
    /// `waves/`, `organize.json` and `organize.html`; reused across runs.
    pub out: PathBuf,
    /// At most this many profilers at once.
    pub jobs: usize,
    /// The clock the plans are made under (RFC 3339); without one, a worksheet that reads the
    /// clock is blocked, as in a run without `--as-of`.
    pub as_of: Option<String>,
    /// What identifies the tool's behaviour (the program's digest): a profile made by another
    /// is made again.
    pub tool_key: String,
    /// The tool, for the catalog entries.
    pub tool: ToolIdentity,
    /// Profile every workbook again.
    pub force: bool,
    /// How large a wave may be.
    pub limits: WaveLimits,
    /// Also write `near-pairs.json`: every pair of workbooks the index proposes, with the
    /// measures the near-duplicate rule reads, whatever their values (to calibrate the rule).
    pub pairs: bool,
    /// What each wave's manifest says beyond its workbooks.
    pub manifest: ManifestDefaults,
}

/// What a wave's manifest says beyond its workbooks, so that it is complete for `fleet run`
/// from the inventory alone: the `[defaults]` of the batch, and whether workbooks that share
/// data are given one model.
#[derive(Debug, Clone, Default)]
pub struct ManifestDefaults {
    /// The lakehouse (`rfm_<scope>_…`).
    pub lakehouse: Option<String>,
    /// Prefixed to each workbook's manifest id for its staging id.
    pub staging_prefix: Option<String>,
    /// Prefixed to each model id.
    pub model_prefix: Option<String>,
    /// The directory of the captures, `<manifest id>.json`, relative to the portfolio's
    /// directory or absolute. The manifests name it for Tableau's rendered views too
    /// (`<manifest id>.evidence.json`, G4c).
    pub captures: Option<PathBuf>,
    /// Give the workbooks of a wave that share data one staging id and one model id (D6). Off
    /// by default: `fleet run` refuses two workbooks on one id until it stages and builds a
    /// shared model from the union of their plans; the manifest then names each shared model in
    /// a comment.
    pub share_models: bool,
}

impl ManifestDefaults {
    /// The longest of the two prefixes: each manifest id and shared model name leaves room for
    /// it, so that a prefixed staging or model id is still a valid one.
    pub fn prefix_len(&self) -> usize {
        [&self.staging_prefix, &self.model_prefix]
            .into_iter()
            .flatten()
            .map(String::len)
            .max()
            .unwrap_or(0)
    }

    /// Refuses prefixes that leave a manifest id fewer than [`analyze::MIN_ID`] characters.
    ///
    /// # Errors
    ///
    /// [`Error::Usage`] naming the prefixes.
    pub fn check(&self) -> Result<(), Error> {
        let most = analyze::MAX_ID - analyze::MIN_ID;
        if self.prefix_len() > most {
            return Err(Error::Usage(format!(
                "a staging or model prefix has at most {most} characters, so that a prefixed id \
                 keeps {} characters of the workbook's name within the {}-character limit",
                analyze::MIN_ID,
                rfm_fabric::stage::MAX_STAGING_ID
            )));
        }
        Ok(())
    }
}

/// Reads the inventory of `dir`: `file` when given, else `dir/inventory.json`, else one made from
/// the `.twb` and `.twbx` files under `dir`. Its files are relative to `dir` in every case (an
/// inventory may be kept apart from the files it describes). Returns it and that directory.
///
/// # Errors
///
/// [`Error::Usage`] naming every problem of an inventory that is not valid; I/O errors.
pub fn inventory(dir: &Path, file: Option<&Path>) -> Result<(Inventory, PathBuf), Error> {
    let file = file
        .map(Path::to_path_buf)
        .or_else(|| Some(dir.join(INVENTORY_FILE)).filter(|f| f.is_file()));
    let (mut inventory, root) = match file {
        Some(file) => {
            let inventory: Inventory = util::read_json(&file)?;
            (inventory, dir.to_path_buf())
        }
        None => {
            if !dir.is_dir() {
                return Err(Error::Usage(format!(
                    "{} is not a directory",
                    dir.display()
                )));
            }
            let files = util::files(dir, &|path, is_dir| {
                let name = path.rsplit('/').next().unwrap_or(path);
                if is_dir {
                    return !name.starts_with('.');
                }
                let lower = name.to_lowercase();
                lower.ends_with(".twbx") || lower.ends_with(".twb")
            })?;
            let workbooks = files
                .into_iter()
                .map(|file| InventoryWorkbook {
                    id: file.clone(),
                    file,
                    name: None,
                    project: None,
                    owner: None,
                    view: None,
                    published: None,
                    updated: None,
                    usage: None,
                    data_sources: Vec::new(),
                    file_sha256: None,
                })
                .collect();
            let inventory = Inventory {
                version: INVENTORY_VERSION,
                origin: Origin::Directory { method: None },
                taken_at: None,
                workbooks,
                data_sources: Vec::new(),
            };
            (inventory, dir.to_path_buf())
        }
    };
    let mut problems = Vec::new();
    if inventory.version != INVENTORY_VERSION {
        problems.push(format!(
            "version {} is not {INVENTORY_VERSION}",
            inventory.version
        ));
    }
    let mut ids = BTreeSet::new();
    for workbook in &inventory.workbooks {
        if workbook.id.is_empty() {
            problems.push(format!("the workbook of {} has no id", workbook.file));
        } else if !ids.insert(workbook.id.as_str()) {
            problems.push(format!("two workbooks have the id {}", workbook.id));
        }
        let path = Path::new(&workbook.file);
        let escapes = path
            .components()
            .any(|c| !matches!(c, Component::Normal(_) | Component::CurDir));
        if workbook.file.is_empty() || escapes {
            problems.push(format!(
                "workbook {}: the file `{}` must be a path inside the portfolio's directory",
                workbook.id, workbook.file
            ));
        }
    }
    if !problems.is_empty() {
        return Err(Error::Usage(format!(
            "the inventory is not valid:\n  {}",
            problems.join("\n  ")
        )));
    }
    inventory.workbooks.sort_by(|a, b| a.id.cmp(&b.id));
    Ok((inventory, root))
}

/// Profiles one workbook in this process and writes its profile to `out`: what the child
/// process of [`profile_all`] runs. The profile's key and id are the parent's to fill.
///
/// # Errors
///
/// I/O errors writing the profile; a workbook that cannot be profiled is a profile with its
/// error.
pub fn profile_to(
    workbook: &Path,
    as_of: Option<&str>,
    tool: ToolIdentity,
    out: &Path,
) -> Result<(), Error> {
    let started = Instant::now();
    let (entry, data, error) = match profile::profile(workbook, as_of, tool) {
        Ok((entry, data)) => (Some(entry), data, None),
        Err(error) => (None, Vec::new(), Some(error.to_string())),
    };
    util::write_json(
        out,
        &Profile {
            version: PROFILE_VERSION,
            key: String::new(),
            id: String::new(),
            file: util::file_name(workbook),
            seconds: util::seconds(started),
            error,
            entry,
            data,
        },
    )
}

/// How a profile is made: `(workbook, profile file)`, which the profiler writes; the CLI runs
/// [`profile_to`] in a child process with a time limit.
pub type Profiler<'a> = dyn Fn(&Path, &Path) -> Spawned + Sync + 'a;

/// The profiles of the inventory's workbooks, in its order: reused when the tool, the file's
/// bytes and the clock are those of the last profile, else made by `profiler`, at most
/// `options.jobs` at a time. Returns them and how many were reused.
///
/// # Errors
///
/// I/O errors on the output directory.
pub fn profile_all(
    inventory: &Inventory,
    root: &Path,
    options: &Options,
    profiler: &Profiler<'_>,
    progress: &(dyn Fn(&str) + Sync),
) -> Result<(Vec<Profile>, usize), Error> {
    let dir = options.out.join("profiles");
    std::fs::create_dir_all(&dir).map_err(Error::io("create", &dir))?;
    let total = inventory.workbooks.len();
    let next = AtomicUsize::new(0);
    let done = AtomicUsize::new(0);
    let reused = AtomicUsize::new(0);
    let results: Mutex<Vec<Option<Result<Profile, Error>>>> =
        Mutex::new((0..total).map(|_| None).collect());
    let work = || {
        loop {
            let i = next.fetch_add(1, Ordering::SeqCst);
            let Some(workbook) = inventory.workbooks.get(i) else {
                break;
            };
            let result = one(workbook, root, &dir, options, profiler);
            if let Ok((_, true)) = &result {
                reused.fetch_add(1, Ordering::SeqCst);
            }
            let n = done.fetch_add(1, Ordering::SeqCst) + 1;
            if let Ok((profile, fresh)) = &result
                && !fresh
            {
                let what = profile.error.as_deref().unwrap_or("profiled");
                progress(&format!(
                    "[{n}/{total}] {} ({:.1} s): {what}",
                    workbook.id, profile.seconds
                ));
            }
            if let Ok(mut results) = results.lock() {
                results[i] = Some(result.map(|(p, _)| p));
            }
        }
    };
    std::thread::scope(|scope| {
        for _ in 0..options.jobs.max(1) {
            scope.spawn(work);
        }
    });
    let results = results
        .into_inner()
        .map_err(|_| Error::Step("a profiler thread panicked".into()))?;
    let mut out = Vec::with_capacity(total);
    for result in results {
        out.push(result.ok_or_else(|| Error::Step("a workbook was not profiled".into()))??);
    }
    Ok((out, reused.into_inner()))
}

/// One workbook's profile, and whether it was reused.
fn one(
    workbook: &InventoryWorkbook,
    root: &Path,
    dir: &Path,
    options: &Options,
    profiler: &Profiler<'_>,
) -> Result<(Profile, bool), Error> {
    let path = util::join(root, &workbook.file);
    let target = dir.join(format!("{}.json", file_key(&workbook.id)));
    let failed = |key: String, error: String, seconds: f64| Profile {
        version: PROFILE_VERSION,
        key,
        id: workbook.id.clone(),
        file: workbook.file.clone(),
        seconds,
        error: Some(error),
        entry: None,
        data: Vec::new(),
    };
    let Ok(digest) = file_sha256(&path) else {
        let profile = failed(String::new(), "the file cannot be read".into(), 0.0);
        util::write_json(&target, &profile)?;
        return Ok((profile, false));
    };
    let key = util::Hasher::new()
        .add("version", PROFILE_VERSION.to_string())
        .add("tool", &options.tool_key)
        .add("file", &digest)
        .add("asOf", options.as_of.as_deref().unwrap_or(""))
        .hex();
    if !options.force
        && let Ok(last) = util::read_json::<Profile>(&target)
        && last.version == PROFILE_VERSION
        && last.key == key
        && last.id == workbook.id
    {
        return Ok((last, true));
    }
    let _ = std::fs::remove_file(&target);
    let started = Instant::now();
    let spawned = profiler(&path, &target);
    let seconds = util::seconds(started);
    let profile = match util::read_json::<Profile>(&target) {
        Ok(mut profile) if spawned.error.is_none() => {
            profile.key = key;
            profile.id.clone_from(&workbook.id);
            profile.file.clone_from(&workbook.file);
            // The wall clock, the process included: what the time limit is measured against.
            profile.seconds = seconds;
            profile
        }
        _ => {
            let error = spawned.error.unwrap_or_else(|| match spawned.exit {
                Some(code) => format!("the profiler exited with {code} and wrote no profile"),
                None => "the profiler wrote no profile".to_owned(),
            });
            // A crash or the time limit may not happen again: tried again on the next run.
            failed(String::new(), error, seconds)
        }
    };
    util::write_json(&target, &profile)?;
    Ok((profile, false))
}

/// A file name for an id: its letters and digits, and a digest so that two ids never share one.
fn file_key(id: &str) -> String {
    let mut name: String = id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .take(60)
        .collect();
    name.push('-');
    name.push_str(&util::sha256(id.as_bytes())[..8]);
    name
}

/// The SHA-256 of a file's bytes, read in blocks.
fn file_sha256(path: &Path) -> std::io::Result<String> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0_u8; 1 << 16];
    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        hasher.update(&buffer[..n]);
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

/// What the portfolio holds.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Totals {
    /// Workbooks in the inventory.
    pub workbooks: usize,
    /// Profiled.
    pub profiled: usize,
    /// Not profiled: an error, a crash or the time limit (in `failures`).
    pub failed: usize,
    /// Profiles reused from the last run.
    pub reused: usize,
    /// Exact copies of another workbook, not counted below.
    pub copies: usize,
    /// The others: the workbooks to migrate, before near-duplicates are decided.
    pub distinct: usize,
    /// Their worksheets (as the app would show them).
    pub worksheets: usize,
    /// Of those, ready: planned, queried and drawn by the tool today, as planned without the
    /// data's statistics (rules that need them, such as `caseVariants`, apply only in a run).
    pub ready: usize,
    /// Their dashboards.
    pub dashboards: usize,
    /// Workbooks whose inventory does not know their published view: their manifests say
    /// [`UNKNOWN_VIEW`], and `fleet run` refuses the manifest until each is given.
    pub without_view: usize,
}

/// The near-duplicate rule and what it found.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Near {
    /// The rule, in words.
    pub rule: String,
    /// The pairs that meet the rule.
    pub pairs: Vec<NearPair>,
    /// The families the pairs join.
    pub families: Vec<Family>,
    /// Pairs alike but below the rule, for a person to look at; not joined.
    pub review: Vec<NearPair>,
}

/// A profile that has no entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Failure {
    /// The workbook.
    pub id: String,
    /// Why.
    pub error: String,
}

/// A promotion candidate of the pattern index, as the report lists it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Candidate {
    /// The level.
    pub kind: PatternKind,
    /// The canonical text.
    pub text: String,
    /// Instances.
    pub instances: usize,
    /// Distinct workbooks.
    pub workbooks: usize,
}

/// One wave's manifest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WaveManifest {
    /// The wave's number.
    pub wave: usize,
    /// The manifest, relative to the output directory.
    pub file: String,
    /// The models its workbooks share (D6), each over two or more of them.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub models: Vec<SharedModel>,
}

/// One semantic model for the workbooks of a wave that share data (D6): its design is the union
/// of what each workbook's plan needs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SharedModel {
    /// The model id: the model prefix, `m_` and the manifest id of the data cluster's first
    /// workbook in a wave (by inventory id), so that it is the same in every wave the cluster
    /// is in.
    pub model_id: String,
    /// The staging id of their one staged copy: a model reads one (the staging prefix and the
    /// same name as the model).
    pub staging_id: String,
    /// The workbooks, by manifest id, in the manifest's order.
    pub workbooks: Vec<String>,
    /// Every workbook of the data cluster that is in a wave, this one or another, by manifest
    /// id: the designs the model is the union of.
    pub cluster: Vec<String>,
    /// Whether the manifest gives them that model id (`share_models`), or names it only.
    pub applied: bool,
}

/// The report of `organize`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Organized {
    /// [`ORGANIZE_VERSION`].
    pub version: u32,
    /// The tool.
    pub tool: ToolIdentity,
    /// The clock the plans were made under.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub as_of: Option<String>,
    /// Where the inventory came from.
    pub origin: Origin,
    /// What the portfolio holds.
    pub totals: Totals,
    /// Exact copies.
    pub copies: Vec<Copies>,
    /// Near-duplicates.
    pub near: Near,
    /// Shared data.
    pub shared_data: SharedData,
    /// The coverage curves, coarse then structural.
    pub coverage: Vec<Coverage>,
    /// Repetition per kind of fingerprint, over the distinct workbooks.
    pub index: BTreeMap<PatternKind, KindSummary>,
    /// The best promotion candidates (the first of the backlog).
    pub candidates: Vec<Candidate>,
    /// What blocks the most worksheets, over the distinct workbooks.
    pub blockers: Vec<ConstructCount>,
    /// The wave plan.
    pub limits: WaveLimits,
    /// The waves, in order.
    pub waves: Vec<Wave>,
    /// Their manifests.
    pub manifests: Vec<WaveManifest>,
    /// Workbooks that were not profiled.
    pub failures: Vec<Failure>,
    /// Seconds per phase.
    pub seconds: BTreeMap<String, f64>,
    /// The index cache: files and bytes.
    pub cache: CacheSize,
    /// The fingerprints compared: their scheme and vocabulary, and the entries set aside as
    /// written under another (none when every profile is this tool's).
    pub fingerprints: FingerprintVersion,
}

/// What identifies the fingerprints a report compares.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FingerprintVersion {
    /// [crate::fingerprint::SCHEME].
    pub scheme: u32,
    /// [crate::fingerprint::VOCABULARY].
    pub vocabulary: u32,
    /// Catalog entries left out of the index: written under another scheme or vocabulary.
    pub set_aside: usize,
}

/// The size of the index cache.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CacheSize {
    /// Files.
    pub files: usize,
    /// Bytes.
    pub bytes: u64,
    /// Catalog entries parsed this run (the others were reused from the cache).
    pub parsed: usize,
}

/// Candidates listed in the report.
const CANDIDATES: usize = 30;

/// Organizes the profiled portfolio: writes the catalog, refreshes the index, analyses, and
/// writes `organize.json`, `organize.html` and one manifest per wave under `options.out`.
///
/// `profiles` are in the inventory's order, one per workbook; `root` is the directory the
/// inventory's files are relative to; `timings` holds the seconds of the phases before this one.
///
/// # Errors
///
/// I/O errors; [`Error::Step`] when an entry cannot be written as YAML.
pub fn organize(
    inventory: &Inventory,
    root: &Path,
    profiles: &[Profile],
    reused: usize,
    options: &Options,
    mut timings: BTreeMap<String, f64>,
) -> Result<Organized, Error> {
    options.manifest.check()?;
    let started = Instant::now();
    let fleet = options.out.join("fleet");
    let slugs = write_catalog(&fleet, profiles)?;
    timings.insert("catalog".into(), util::seconds(started));

    let started = Instant::now();
    let cache_path = options.out.join("index-cache.json");
    let refreshed = index::refresh(&fleet, Some(&cache_path))?;
    timings.insert("index".into(), util::seconds(started));

    let started = Instant::now();
    let books: Vec<Book<'_>> = inventory
        .workbooks
        .iter()
        .zip(profiles)
        .zip(&slugs)
        .map(|((workbook, profile), slug)| Book {
            workbook,
            profile,
            slug: slug.as_deref(),
        })
        .collect();
    let profiled: Vec<Book<'_>> = books.iter().copied().filter(|b| b.slug.is_some()).collect();
    let copies = analyze::copies(&profiled);
    let copy_ids: BTreeSet<&str> = copies
        .iter()
        .flat_map(|c| c.copies.iter().map(String::as_str))
        .collect();
    let reps: Vec<Book<'_>> = profiled
        .iter()
        .copied()
        .filter(|b| !copy_ids.contains(b.workbook.id.as_str()))
        .collect();
    let rep_slugs: BTreeMap<&str, usize> = reps
        .iter()
        .enumerate()
        .filter_map(|(i, b)| b.slug.map(|s| (s, i)))
        .collect();
    let index = PatternIndex::of(
        refreshed
            .cache
            .files
            .values()
            .filter(|c| c.slug.as_deref().is_some_and(|s| rep_slugs.contains_key(s))),
    );
    let backlog = index::backlog(&index, &BTreeMap::new());
    let (shared_data, cluster_of) = analyze::shared_data(&reps);
    let (pairs, review): (Vec<_>, Vec<_>) =
        analyze::near_pairs(&reps, &backlog.similar, &rep_slugs, false)
            .into_iter()
            .partition(|p| p.structure >= analyze::NEAR_STRUCTURE);
    if options.pairs {
        let all = analyze::near_pairs(&reps, &backlog.similar, &rep_slugs, true);
        util::write_json(&options.out.join("near-pairs.json"), &all)?;
    }
    let cluster_ids: BTreeMap<&str, BTreeSet<usize>> = cluster_of
        .iter()
        .map(|(id, clusters)| (id.as_str(), clusters.clone()))
        .collect();
    let families = analyze::families(&pairs, &cluster_ids);
    let coverage = vec![
        analyze::coverage(&index, PatternKind::Coarse),
        analyze::coverage(&index, PatternKind::Structural),
    ];
    // Units of a wave: workbooks that share a data cluster, and near-duplicates.
    let at: BTreeMap<&str, usize> = reps
        .iter()
        .enumerate()
        .map(|(i, b)| (b.workbook.id.as_str(), i))
        .collect();
    let mut joins = Vec::new();
    let mut first_of: BTreeMap<usize, usize> = BTreeMap::new();
    for (id, clusters) in &cluster_of {
        let Some(i) = at.get(id.as_str()) else {
            continue;
        };
        for cluster in clusters {
            match first_of.get(cluster) {
                Some(first) => joins.push((*first, *i)),
                None => {
                    first_of.insert(*cluster, *i);
                }
            }
        }
    }
    for pair in &pairs {
        if let (Some(a), Some(b)) = (at.get(pair.a.as_str()), at.get(pair.b.as_str())) {
            joins.push((*a, *b));
        }
    }
    let waves = analyze::waves(&reps, &joins, options.limits, options.manifest.prefix_len());
    let mut blocker_counts: BTreeMap<&str, (usize, usize)> = BTreeMap::new();
    for book in &reps {
        let Some(support) = book.profile.entry.as_ref().and_then(|e| e.support.as_ref()) else {
            continue;
        };
        for (key, n) in &support.blockers {
            let entry = blocker_counts.entry(key).or_default();
            entry.0 += n;
            entry.1 += 1;
        }
    }
    let blockers = analyze::ranked(blocker_counts);
    // Across a portfolio, what repeats across workbooks comes first; then the backlog's order.
    let mut candidates: Vec<Candidate> = backlog
        .candidates
        .iter()
        .map(|c| Candidate {
            kind: c.kind,
            text: c.text.clone(),
            instances: c.instances,
            workbooks: c.apps,
        })
        .collect();
    candidates.sort_by(|a, b| {
        b.workbooks
            .cmp(&a.workbooks)
            .then(b.instances.cmp(&a.instances))
    });
    candidates.truncate(CANDIDATES);
    let support = |b: &Book<'_>| b.profile.entry.as_ref().and_then(|e| e.support.clone());
    let totals = Totals {
        workbooks: inventory.workbooks.len(),
        profiled: profiled.len(),
        failed: books.len() - profiled.len(),
        reused,
        copies: copy_ids.len(),
        distinct: reps.len(),
        worksheets: reps.iter().filter_map(support).map(|s| s.worksheets).sum(),
        ready: reps
            .iter()
            .filter_map(support)
            .map(|s| s.ready.unwrap_or(0))
            .sum(),
        dashboards: reps.iter().filter_map(support).map(|s| s.dashboards).sum(),
        without_view: reps
            .iter()
            .filter(|b| view_of(b.workbook).is_none())
            .count(),
    };
    let failures = books
        .iter()
        .filter(|b| b.slug.is_none())
        .map(|b| Failure {
            id: b.workbook.id.clone(),
            error: b.profile.error.clone().unwrap_or_else(|| "no entry".into()),
        })
        .collect();
    timings.insert("analyses".into(), util::seconds(started));

    let started = Instant::now();
    let model_of = model_of(&shared_data, &waves, options.manifest.prefix_len());
    let manifests = write_waves(
        &options.out.join("waves"),
        root,
        &reps,
        &waves,
        &options.manifest,
        &model_of,
    )?;
    timings.insert("waves".into(), util::seconds(started));
    let cache = cache_size(&cache_path, refreshed.parsed.len());
    let report = Organized {
        version: ORGANIZE_VERSION,
        tool: options.tool.clone(),
        as_of: options.as_of.clone(),
        origin: inventory.origin.clone(),
        totals,
        copies,
        near: Near {
            rule: near_rule(),
            pairs,
            families,
            review,
        },
        shared_data,
        coverage,
        index: backlog.summary,
        candidates,
        blockers,
        limits: options.limits,
        waves,
        manifests,
        failures,
        seconds: timings,
        cache,
        fingerprints: FingerprintVersion {
            scheme: crate::fingerprint::SCHEME,
            vocabulary: crate::fingerprint::VOCABULARY,
            set_aside: refreshed.set_aside().len(),
        },
    };
    util::write_json(&options.out.join("organize.json"), &report)?;
    util::write(&options.out.join("organize.html"), page::render(&report))?;
    Ok(report)
}

/// The near-duplicate rule, in words.
fn near_rule() -> String {
    format!(
        "two distinct workbooks are near-duplicates when they share at least {}% of the \
         fingerprints of what they draw, compute, read and lay out (worksheet structures, \
         calculation templates, data sources, dashboards, zone groups), and at least {} of them; \
         pairs from {}% are listed to look at",
        analyze::NEAR_STRUCTURE,
        analyze::NEAR_MIN_SHARED,
        analyze::NEAR_REVIEW
    )
}

/// The view a run compares against, when the inventory knows one.
fn view_of(workbook: &InventoryWorkbook) -> Option<&str> {
    workbook
        .view
        .as_deref()
        .filter(|v| v.starts_with("https://"))
}

/// Writes one catalog entry per profiled workbook under `fleet/catalog/`, each slug unique (the
/// app's package name, then `-2`, `-3`, … in the inventory's order), rewriting only what changed
/// and removing entries no workbook has any more. Returns each profile's slug.
fn write_catalog(fleet: &Path, profiles: &[Profile]) -> Result<Vec<Option<String>>, Error> {
    let dir = fleet.join("catalog");
    std::fs::create_dir_all(&dir).map_err(Error::io("create", &dir))?;
    let mut used: BTreeSet<String> = BTreeSet::new();
    let mut slugs = Vec::with_capacity(profiles.len());
    for profile in profiles {
        let Some(entry) = &profile.entry else {
            slugs.push(None);
            continue;
        };
        let base = entry.slug.clone();
        let mut slug = base.clone();
        let mut n = 1;
        while !used.insert(slug.clone()) {
            n += 1;
            slug = format!("{base}-{n}");
        }
        let mut entry = entry.clone();
        entry.slug.clone_from(&slug);
        let text = entry.to_yaml().map_err(|e| Error::Step(e.to_string()))?;
        let path = dir.join(format!("{slug}.yaml"));
        if std::fs::read_to_string(&path).ok().as_deref() != Some(text.as_str()) {
            util::write(&path, text)?;
        }
        slugs.push(Some(slug));
    }
    for name in util::files(&dir, &|_, is_dir| !is_dir)? {
        let stale = name
            .strip_suffix(".yaml")
            .is_none_or(|slug| !used.contains(slug));
        if stale {
            util::remove_file(&dir.join(&name))?;
        }
    }
    Ok(slugs)
}

/// The size of the index cache: the file, or the directory it is split into.
fn cache_size(cache: &Path, parsed: usize) -> CacheSize {
    let mut files = 0;
    let mut bytes = 0;
    if let Ok(meta) = std::fs::metadata(cache) {
        files += 1;
        bytes += meta.len();
    }
    let split = index::split_dir(cache);
    for name in util::files(&split, &|_, _| true).unwrap_or_default() {
        if let Ok(meta) = std::fs::metadata(split.join(&name)) {
            files += 1;
            bytes += meta.len();
        }
    }
    CacheSize {
        files,
        bytes,
        parsed,
    }
}

/// A wave's manifest as written: what `fleet run` reads (`batch::Manifest`).
#[derive(Serialize)]
struct ManifestText<'a> {
    version: u32,
    #[serde(skip_serializing_if = "DefaultsText::is_empty")]
    defaults: DefaultsText<'a>,
    workbook: Vec<ManifestEntry<'a>>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    model: Vec<ModelText>,
}

/// `[[model]]`: a model shared by the workbooks of a data cluster (`share_models`), with every
/// workbook of the cluster, in this wave or another, so that each member's run derives and
/// deploys the same union of their designs.
#[derive(Serialize)]
struct ModelText {
    id: String,
    staging_id: String,
    workbooks: Vec<String>,
}

/// `[defaults]` as `batch::Defaults` reads it.
#[derive(Serialize)]
struct DefaultsText<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    lakehouse: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    staging_prefix: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    model_prefix: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    captures: Option<String>,
    /// Tableau's rendered views (`oracle evidence --out <id>.evidence.json`) for G4c: the
    /// captures' directory, so that a wave captured into one directory is judged by G4c.
    #[serde(skip_serializing_if = "Option::is_none")]
    evidence: Option<String>,
}

impl DefaultsText<'_> {
    fn is_empty(&self) -> bool {
        self.lakehouse.is_none()
            && self.staging_prefix.is_none()
            && self.model_prefix.is_none()
            && self.captures.is_none()
            && self.evidence.is_none()
    }
}

#[derive(Serialize)]
struct ManifestEntry<'a> {
    id: &'a str,
    workbook: String,
    view_url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    staging_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    model_id: Option<String>,
}

/// The model of each workbook (by inventory id) of a data cluster, without the model prefix:
/// `m_` and the manifest id of the cluster's first workbook that is in a wave. Never a
/// workbook's own staging id, so that every member names its model tables alike
/// (`<model id>__<staged table>_model`), and unique over the portfolio.
fn model_of(shared: &SharedData, waves: &[Wave], prefix: usize) -> BTreeMap<String, String> {
    let manifest_ids: BTreeMap<&str, &str> = waves
        .iter()
        .flat_map(|w| &w.workbooks)
        .map(|w| (w.id.as_str(), w.manifest_id.as_str()))
        .collect();
    let mut used = BTreeSet::new();
    let mut out = BTreeMap::new();
    for cluster in &shared.clusters {
        let Some(first) = cluster
            .workbooks
            .iter()
            .find_map(|id| manifest_ids.get(id.as_str()))
        else {
            continue;
        };
        let mut base = format!("m_{first}");
        base.truncate((rfm_fabric::stage::MAX_STAGING_ID - 3).saturating_sub(prefix));
        let base = base.trim_end_matches('_').to_owned();
        let mut name = base.clone();
        let mut n = 1;
        while !used.insert(name.clone()) {
            n += 1;
            name = format!("{base}_{n}");
        }
        for id in &cluster.workbooks {
            out.insert(id.clone(), name.clone());
        }
    }
    out
}

/// A workbook of a shared model's data cluster: its manifest id and its path from the manifest.
type Member = (String, String);

/// Writes `wave-NN.toml` per wave under `dir`, removing the manifests of waves there are no more
/// of. Each workbook's staging id is its manifest id (after the staging prefix), so that two
/// workbooks of a portfolio never share a staged copy by accident. Workbooks that share data
/// are named as sharing one model (`model_of`); with `share_models` they are given its ids and
/// the manifest lists the model with every workbook of its cluster (`[[model]]`).
fn write_waves(
    dir: &Path,
    root: &Path,
    books: &[Book<'_>],
    waves: &[Wave],
    defaults: &ManifestDefaults,
    model_of: &BTreeMap<String, String>,
) -> Result<Vec<WaveManifest>, Error> {
    std::fs::create_dir_all(dir).map_err(Error::io("create", dir))?;
    let by_id: BTreeMap<&str, &Book<'_>> =
        books.iter().map(|b| (b.workbook.id.as_str(), b)).collect();
    let mut out = Vec::with_capacity(waves.len());
    let mut names = BTreeSet::new();
    // Every member of a model's data cluster in any wave, in wave order: (manifest id, path).
    let cluster = |model: &str| -> Vec<Member> {
        waves
            .iter()
            .flat_map(|w| &w.workbooks)
            .filter(|w| model_of.get(&w.id).is_some_and(|m| m == model))
            .filter_map(|w| {
                let book = by_id.get(w.id.as_str())?;
                Some((
                    w.manifest_id.clone(),
                    relative_path(dir, &util::join(root, &book.workbook.file)),
                ))
            })
            .collect()
    };
    let prefix = defaults.model_prefix.as_deref().unwrap_or("");
    let staging_prefix = defaults.staging_prefix.as_deref().unwrap_or("");
    for wave in waves {
        let mut workbooks = Vec::with_capacity(wave.workbooks.len());
        let mut unknown = 0;
        // The shared models of this wave's workbooks: those whose cluster has two members or
        // more in the waves (a unit larger than a wave fills consecutive waves).
        let mut groups: BTreeMap<&str, (Vec<String>, Vec<Member>)> = BTreeMap::new();
        for w in &wave.workbooks {
            if let Some(model) = model_of.get(&w.id) {
                groups
                    .entry(model.as_str())
                    .or_insert_with(|| (Vec::new(), cluster(model)))
                    .0
                    .push(w.manifest_id.clone());
            }
        }
        groups.retain(|_, (_, members)| members.len() > 1);
        let models: Vec<SharedModel> = groups
            .iter()
            .map(|(model, (here, members))| SharedModel {
                model_id: format!("{prefix}{model}"),
                staging_id: format!("{staging_prefix}{model}"),
                workbooks: here.clone(),
                cluster: members.iter().map(|(id, _)| id.clone()).collect(),
                applied: defaults.share_models,
            })
            .collect();
        let model_text: Vec<ModelText> = groups
            .iter()
            .filter(|_| defaults.share_models)
            .map(|(model, (_, members))| ModelText {
                id: format!("{prefix}{model}"),
                staging_id: format!("{staging_prefix}{model}"),
                workbooks: members.iter().map(|(_, path)| path.clone()).collect(),
            })
            .collect();
        for w in &wave.workbooks {
            let Some(book) = by_id.get(w.id.as_str()) else {
                continue;
            };
            let view = view_of(book.workbook).map_or_else(
                || {
                    unknown += 1;
                    format!("{UNKNOWN_VIEW}{}", w.manifest_id)
                },
                str::to_owned,
            );
            let shared = model_of
                .get(&w.id)
                .filter(|m| defaults.share_models && groups.contains_key(m.as_str()));
            workbooks.push(ManifestEntry {
                id: &w.manifest_id,
                workbook: relative_path(dir, &util::join(root, &book.workbook.file)),
                view_url: view,
                // A model reads one staged copy, so the workbooks of a shared model share it
                // too. Otherwise, with a prefix the batch makes the staging id from it and the
                // manifest id.
                staging_id: match shared {
                    Some(m) => Some(format!("{staging_prefix}{m}")),
                    None => defaults
                        .staging_prefix
                        .is_none()
                        .then(|| w.manifest_id.clone()),
                },
                model_id: shared.map(|m| format!("{prefix}{m}")),
            });
        }
        let captures = defaults
            .captures
            .as_ref()
            .map(|c| relative_path(dir, &root.join(c)));
        let body = toml::to_string(&ManifestText {
            version: crate::batch::MANIFEST_VERSION,
            defaults: DefaultsText {
                lakehouse: defaults.lakehouse.as_deref(),
                staging_prefix: defaults.staging_prefix.as_deref(),
                model_prefix: defaults.model_prefix.as_deref(),
                evidence: captures.clone(),
                captures,
            },
            workbook: workbooks,
            model: model_text,
        })
        .map_err(|e| Error::Step(format!("cannot write wave {}: {e}", wave.number)))?;
        let mut header = format!(
            "# Wave {} of the portfolio, written by `rayfin-migrate fleet organize`: {} workbooks, \
             {} worksheets, {} of them ready ({}).\n",
            wave.number,
            wave.workbooks.len(),
            wave.worksheets,
            wave.ready,
            wave.tier.label()
        );
        if !wave.gates.is_empty() {
            let gates: Vec<String> = wave
                .gates
                .iter()
                .take(5)
                .map(|g| format!("{} {} ({} worksheets)", g.lane, g.construct, g.count))
                .collect();
            header.push_str(&format!("# Blocked by: {}.\n", gates.join(", ")));
        }
        for model in &models {
            let others = model.cluster.len() - model.workbooks.len();
            header.push_str(&format!(
                "# Shared data (D6): {} read the same data{}; one staged copy, {}, and one \
                 model, {}, the union of their plans ({}).\n",
                model.workbooks.join(", "),
                if others == 0 {
                    String::new()
                } else if others == 1 {
                    " with one workbook of another wave".to_owned()
                } else {
                    format!(" with {others} workbooks of other waves")
                },
                model.staging_id,
                model.model_id,
                if model.applied {
                    "`[[model]]` below; `fleet run` does not accept it yet"
                } else {
                    "not applied: `--share-models` writes it, which `fleet run` does not accept \
                     yet"
                }
            ));
        }
        if unknown > 0 {
            header.push_str(&format!(
                "# {unknown} views are not known: replace {UNKNOWN_VIEW}… with the published view \
                 before running.\n"
            ));
        }
        let name = format!("wave-{:02}.toml", wave.number);
        util::write(&dir.join(&name), format!("{header}\n{body}"))?;
        names.insert(name.clone());
        out.push(WaveManifest {
            wave: wave.number,
            file: format!("waves/{name}"),
            models,
        });
    }
    for name in util::files(dir, &|_, is_dir| !is_dir)? {
        if name.starts_with("wave-") && name.ends_with(".toml") && !names.contains(&name) {
            util::remove_file(&dir.join(&name))?;
        }
    }
    Ok(out)
}

/// `target` relative to the directory `from`, with `/`: `../..` up to their common ancestor;
/// `target` as it is when they share no more than a drive's root.
fn relative_path(from: &Path, target: &Path) -> String {
    let (Ok(from), Ok(target)) = (std::path::absolute(from), std::path::absolute(target)) else {
        return util::relative(Path::new(""), target);
    };
    let normal = |p: &Path| -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for c in p.components() {
            match c {
                Component::CurDir => {}
                Component::ParentDir => {
                    out.pop();
                }
                other => out.push(other.as_os_str().to_string_lossy().into_owned()),
            }
        }
        out
    };
    let (from, target_parts) = (normal(&from), normal(&target));
    let same = |a: &String, b: &String| {
        if cfg!(windows) {
            a.eq_ignore_ascii_case(b)
        } else {
            a == b
        }
    };
    let common = from
        .iter()
        .zip(&target_parts)
        .take_while(|(a, b)| same(a, b))
        .count();
    let root = target
        .components()
        .take_while(|c| matches!(c, Component::Prefix(_) | Component::RootDir))
        .count();
    // Sharing only the drive's root is not a common ancestor worth keeping: the path as it is.
    if common <= root {
        return target.to_string_lossy().replace('\\', "/");
    }
    let mut parts: Vec<&str> = vec![".."; from.len() - common];
    parts.extend(target_parts[common..].iter().map(String::as_str));
    parts.join("/")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tool() -> ToolIdentity {
        ToolIdentity {
            version: "0".into(),
            commit: "0".into(),
        }
    }

    #[test]
    fn an_inventory_is_made_from_the_files_and_one_that_escapes_its_directory_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        util::write(&dir.path().join("b/two.twbx"), "x").unwrap();
        util::write(&dir.path().join("one.TWB"), "x").unwrap();
        util::write(&dir.path().join(".hidden/three.twbx"), "x").unwrap();
        util::write(&dir.path().join("notes.txt"), "x").unwrap();
        let (inventory, root) = inventory(dir.path(), None).unwrap();
        let ids: Vec<&str> = inventory.workbooks.iter().map(|w| w.id.as_str()).collect();
        assert_eq!(ids, ["b/two.twbx", "one.TWB"]);
        assert_eq!(root, dir.path());

        let mut bad = inventory.clone();
        bad.workbooks[0].file = "../outside.twbx".into();
        bad.workbooks[1].id = bad.workbooks[0].id.clone();
        util::write_json(&dir.path().join(INVENTORY_FILE), &bad).unwrap();
        let Err(Error::Usage(message)) = super::inventory(dir.path(), None) else {
            panic!("an escaping inventory was accepted");
        };
        assert!(
            message.contains("inside the portfolio's directory"),
            "{message}"
        );
        assert!(message.contains("two workbooks have the id"), "{message}");
    }

    #[test]
    fn a_relative_path_climbs_to_the_common_ancestor() {
        let dir = tempfile::tempdir().unwrap();
        let from = dir.path().join("out/waves");
        let to = dir.path().join("in/a b/w.twbx");
        assert_eq!(relative_path(&from, &to), "../../in/a b/w.twbx");
    }

    #[test]
    fn a_prefix_that_leaves_no_room_for_the_workbook_s_name_is_refused() {
        let with = |prefix: &str| ManifestDefaults {
            staging_prefix: Some("s_".into()),
            model_prefix: Some(prefix.into()),
            ..ManifestDefaults::default()
        };
        let most = analyze::MAX_ID - analyze::MIN_ID;
        assert!(with(&"m".repeat(most)).check().is_ok());
        assert!(matches!(
            with(&"m".repeat(most + 1)).check(),
            Err(Error::Usage(_))
        ));
    }

    /// The whole of `organize` on a synthetic portfolio, the profiler a closure: profiles are
    /// reused on a second run, a crash is a row, and every wave's manifest is one `fleet run`
    /// accepts.
    #[test]
    fn organize_reuses_profiles_reports_crashes_and_writes_manifests_fleet_run_accepts() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("in");
        for name in ["a.twbx", "b.twbx", "crash.twbx"] {
            util::write(&input.join(name), name).unwrap();
        }
        let (inventory, root) = inventory(&input, None).unwrap();
        let options = Options {
            out: dir.path().join("out"),
            jobs: 2,
            as_of: None,
            tool_key: "k".into(),
            tool: tool(),
            force: false,
            limits: WaveLimits::default(),
            pairs: false,
            manifest: ManifestDefaults::default(),
        };
        let calls = AtomicUsize::new(0);
        let profiler = |workbook: &Path, out: &Path| {
            calls.fetch_add(1, Ordering::SeqCst);
            let name = util::file_name(workbook);
            if name == "crash.twbx" {
                return Spawned {
                    exit: None,
                    error: Some("the time limit of 1 s passed".into()),
                };
            }
            let profile = analyze::tests::profile(&name, 2, 2, "", Vec::new());
            util::write_json(out, &profile).unwrap();
            Spawned {
                exit: Some(0),
                error: None,
            }
        };
        let (profiles, reused) =
            profile_all(&inventory, &root, &options, &profiler, &|_| {}).unwrap();
        assert_eq!((reused, calls.load(Ordering::SeqCst)), (0, 3));
        let report = organize(
            &inventory,
            &root,
            &profiles,
            reused,
            &options,
            BTreeMap::new(),
        )
        .unwrap();
        assert_eq!(report.totals.profiled, 2);
        assert_eq!(report.failures[0].id, "crash.twbx");
        assert_eq!(report.waves.len(), 1);
        let Err(crate::Error::Usage(message)) =
            crate::batch::load(&options.out.join(&report.manifests[0].file))
        else {
            panic!("a wave whose views are not known does not run until they are given");
        };
        assert_eq!(message.matches("no view known").count(), 2, "{message}");
        let page = std::fs::read_to_string(options.out.join("organize.html")).unwrap();
        assert!(page.contains("Plans made without a clock"), "{page}");
        assert!(
            page.contains("No entry was written under another."),
            "{page}"
        );

        let (_, reused) = profile_all(&inventory, &root, &options, &profiler, &|_| {}).unwrap();
        // The crashed workbook is tried again; the others are reused.
        assert_eq!((reused, calls.load(Ordering::SeqCst)), (2, 4));
    }

    /// A wave's manifest is complete from the inventory and the options: `[defaults]` names the
    /// lakehouse, the prefixes and the captures; workbooks that share data are named as sharing
    /// one model; with `share_models` they are given its ids and the manifest lists the model
    /// with every workbook of the data cluster, which `fleet run` does not accept yet.
    #[test]
    fn a_waves_manifest_says_its_defaults_and_the_model_its_workbooks_share() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("in");
        for name in ["a.twbx", "b.twbx", "c.twbx"] {
            util::write(&input.join(name), name).unwrap();
        }
        let (mut inventory, root) = inventory(&input, None).unwrap();
        for workbook in &mut inventory.workbooks {
            workbook.view = Some(format!("https://example.test/views/{}", workbook.id));
        }
        let profiler = |workbook: &Path, out: &Path| {
            let name = util::file_name(workbook);
            let extract = if name == "c.twbx" { "y" } else { "x" };
            let sources = vec![analyze::tests::data(Some(extract), None, "s")];
            let profile = analyze::tests::profile(&name, 2, 2, "", sources);
            util::write_json(out, &profile).unwrap();
            Spawned {
                exit: Some(0),
                error: None,
            }
        };
        let run = |share_models: bool, per_wave: usize, name: &str| {
            let options = Options {
                out: dir.path().join(name),
                jobs: 1,
                as_of: Some("2026-05-01T00:00:00Z[UTC]".into()),
                tool_key: "k".into(),
                tool: tool(),
                force: false,
                limits: WaveLimits {
                    workbooks: per_wave,
                    ..WaveLimits::default()
                },
                pairs: false,
                manifest: ManifestDefaults {
                    lakehouse: Some("rfm_t_lakehouse".into()),
                    staging_prefix: Some("t_".into()),
                    model_prefix: Some("t_".into()),
                    captures: Some("caps".into()),
                    share_models,
                },
            };
            let (profiles, reused) =
                profile_all(&inventory, &root, &options, &profiler, &|_| {}).unwrap();
            let report = organize(
                &inventory,
                &root,
                &profiles,
                reused,
                &options,
                BTreeMap::new(),
            )
            .unwrap();
            (options, report)
        };

        let (options, report) = run(false, 12, "out");
        let manifest = &report.manifests[0];
        assert_eq!(
            manifest.models,
            [SharedModel {
                model_id: "t_m_a".into(),
                staging_id: "t_m_a".into(),
                workbooks: vec!["a".into(), "b".into()],
                cluster: vec!["a".into(), "b".into()],
                applied: false,
            }]
        );
        let page = std::fs::read_to_string(options.out.join("organize.html")).unwrap();
        assert!(
            page.contains("Plans made as of 2026-05-01T00:00:00Z[UTC]"),
            "{page}"
        );
        let mut jobs = crate::batch::load(&options.out.join(&manifest.file)).unwrap();
        jobs.sort_by(|x, y| x.id.cmp(&y.id));
        let ids: Vec<(&str, Option<&str>, Option<&str>)> = jobs
            .iter()
            .map(|j| {
                (
                    j.id.as_str(),
                    j.staging_id.as_deref(),
                    j.model_id.as_deref(),
                )
            })
            .collect();
        assert_eq!(
            ids,
            [
                ("a", Some("t_a"), Some("t_a")),
                ("b", Some("t_b"), Some("t_b")),
                ("c", Some("t_c"), Some("t_c")),
            ]
        );
        assert_eq!(jobs[0].lakehouse.as_deref(), Some("rfm_t_lakehouse"));
        util::write(&input.join("caps/a.json"), "{}").unwrap();
        let jobs = crate::batch::load(&options.out.join(&manifest.file)).unwrap();
        let a = jobs.iter().find(|j| j.id == "a").unwrap();
        assert_eq!(
            a.capture,
            Some(options.out.join("waves/../../in/caps/a.json"))
        );
        assert_eq!(
            a.evidence, None,
            "no evidence capture: G4c is not evaluable"
        );
        util::write(&input.join("caps/a.evidence.json"), "{}").unwrap();
        let jobs = crate::batch::load(&options.out.join(&manifest.file)).unwrap();
        let a = jobs.iter().find(|j| j.id == "a").unwrap();
        assert_eq!(
            a.evidence,
            Some(options.out.join("waves/../../in/caps/a.evidence.json")),
            "the evidence beside the capture is the one G4c judges by"
        );

        let (options, report) = run(true, 12, "shared");
        let text = std::fs::read_to_string(options.out.join(&report.manifests[0].file)).unwrap();
        let value: toml::Table = toml::from_str(&text).unwrap();
        let entries = value["workbook"].as_array().unwrap();
        let ids = |e: &toml::Value| {
            (
                e["id"].as_str().unwrap().to_owned(),
                e.get("staging_id")
                    .and_then(|v| v.as_str())
                    .map(str::to_owned),
                e.get("model_id")
                    .and_then(|v| v.as_str())
                    .map(str::to_owned),
            )
        };
        let shared = |id: &str| (id.to_owned(), Some("t_m_a".into()), Some("t_m_a".into()));
        assert_eq!(
            entries.iter().map(ids).collect::<Vec<_>>(),
            [shared("a"), shared("b"), ("c".into(), None, None)]
        );
        let expected: toml::Table = toml::from_str(
            "[[model]]\nid = \"t_m_a\"\nstaging_id = \"t_m_a\"\n\
             workbooks = [\"../../in/a.twbx\", \"../../in/b.twbx\"]\n",
        )
        .unwrap();
        assert_eq!(value["model"], expected["model"]);
        let Err(Error::Usage(message)) =
            crate::batch::load(&options.out.join("waves/wave-01.toml"))
        else {
            panic!("the batch accepted a shared model: change this test with it");
        };
        // The batch reads the table and checks it; it refuses it only because the data path does
        // not yet build one model from several workbooks.
        assert!(
            message.contains("model t_m_a is shared by 2 workbooks")
                && message.contains("the data path does not yet build one model"),
            "{message}"
        );
        assert!(
            !message.contains("unknown field") && !message.contains("share the"),
            "{message}"
        );

        // A data cluster larger than a wave fills consecutive waves: each wave's manifest lists
        // the model with every workbook of the cluster, so that every member's run derives the
        // same union.
        let (options, report) = run(true, 1, "split");
        let with_a: Vec<&WaveManifest> = report
            .manifests
            .iter()
            .filter(|m| !m.models.is_empty())
            .collect();
        assert_eq!(
            with_a
                .iter()
                .map(|m| (m.models[0].workbooks.clone(), m.models[0].cluster.clone()))
                .collect::<Vec<_>>(),
            [
                (vec!["a".to_owned()], vec!["a".to_owned(), "b".to_owned()]),
                (vec!["b".to_owned()], vec!["a".to_owned(), "b".to_owned()]),
            ]
        );
        for manifest in with_a {
            let text = std::fs::read_to_string(options.out.join(&manifest.file)).unwrap();
            assert!(
                text.contains("workbooks = [\"../../in/a.twbx\", \"../../in/b.twbx\"]"),
                "{text}"
            );
            assert!(text.contains("with one workbook of another wave"), "{text}");
        }
    }
}
