//! The analyses of a profiled portfolio: duplicates, shared data, the coverage curve and the wave
//! plan. Pure functions of the profiles and the pattern index, so that they are tested on
//! synthetic portfolios and their result does not depend on the order of the inventory.

use std::collections::{BTreeMap, BTreeSet};

use rfm_ir::catalog::PatternKind;
use rfm_ir::organize::InventoryWorkbook;
use serde::Serialize;

use super::profile::Profile;
use crate::index::{self, PatternIndex};
use crate::portfolio::ConstructCount;

/// Two workbooks are near-duplicates when they share at least this share (percent) of the
/// fingerprints of what they draw, compute, read and lay out ([`index::similar`])…
pub const NEAR_STRUCTURE: usize = 60;

/// …and at least this many of those fingerprints: two one-sheet workbooks of a common chart
/// shape are not a copy of each other. Worksheet names are not part of the rule (a copy whose
/// sheets were all renamed is still the copy); the share of names both have is reported.
pub const NEAR_MIN_SHARED: usize = 4;

/// Pairs that share at least this share, and [`NEAR_MIN_SHARED`] fingerprints, but less than
/// [`NEAR_STRUCTURE`], are listed for a person to look at (an edition of another year, a
/// variant in another theme) and not joined.
pub const NEAR_REVIEW: usize = 30;

/// The points of the coverage curve.
pub const COVERAGE_POINTS: [usize; 5] = [1, 5, 10, 20, 50];

/// One workbook of the portfolio, as the analyses see it.
#[derive(Debug, Clone, Copy)]
pub struct Book<'a> {
    /// The inventory's record.
    pub workbook: &'a InventoryWorkbook,
    /// Its profile.
    pub profile: &'a Profile,
    /// Its slug in the catalog, when it has an entry.
    pub slug: Option<&'a str>,
}

impl Book<'_> {
    fn content(&self) -> Option<&str> {
        self.profile
            .entry
            .as_ref()
            .and_then(|e| e.source.content_sha256.as_deref())
    }

    fn views(&self) -> u64 {
        self.workbook.usage.as_ref().map_or(0, |u| u.views)
    }

    fn worksheets(&self) -> usize {
        self.support().map_or(0, |s| s.worksheets)
    }

    fn ready(&self) -> usize {
        self.support().and_then(|s| s.ready).unwrap_or(0)
    }

    fn support(&self) -> Option<&rfm_ir::catalog::Support> {
        self.profile.entry.as_ref().and_then(|e| e.support.as_ref())
    }

    fn sheet_names(&self) -> BTreeSet<&str> {
        self.profile
            .entry
            .as_ref()
            .map(|e| {
                e.fingerprints
                    .worksheets
                    .iter()
                    .map(|w| w.worksheet.as_str())
                    .collect()
            })
            .unwrap_or_default()
    }
}

/// Disjoint sets over `0..n`, each named by its least member, so that the partition does not
/// depend on the order of the unions.
pub(crate) struct Sets(Vec<usize>);

impl Sets {
    pub(crate) fn new(n: usize) -> Self {
        Self((0..n).collect())
    }

    pub(crate) fn find(&mut self, mut x: usize) -> usize {
        while self.0[x] != x {
            self.0[x] = self.0[self.0[x]];
            x = self.0[x];
        }
        x
    }

    pub(crate) fn union(&mut self, a: usize, b: usize) {
        let (a, b) = (self.find(a), self.find(b));
        if a != b {
            let (low, high) = (a.min(b), a.max(b));
            self.0[high] = low;
        }
    }

    /// The sets with more than one member (or all, with `singletons`), each sorted, in the
    /// order of their least member.
    pub(crate) fn groups(&mut self, singletons: bool) -> Vec<Vec<usize>> {
        let mut by_root: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        for x in 0..self.0.len() {
            let root = self.find(x);
            by_root.entry(root).or_default().push(x);
        }
        by_root
            .into_values()
            .filter(|g| singletons || g.len() > 1)
            .collect()
    }
}

/// Copies of one workbook: the same content under several entries.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Copies {
    /// The content digest (`rfm_tableau::content_sha256`).
    pub content: String,
    /// The one to migrate: the most viewed, then the most recently updated, then the least id.
    pub keep: String,
    /// The others: not migrated, their users sent to the kept one's app.
    pub copies: Vec<String>,
}

/// Exact copies, by content.
pub fn copies(books: &[Book<'_>]) -> Vec<Copies> {
    let mut by_content: BTreeMap<&str, Vec<&Book<'_>>> = BTreeMap::new();
    for book in books {
        if let Some(content) = book.content() {
            by_content.entry(content).or_default().push(book);
        }
    }
    let mut out: Vec<Copies> = by_content
        .into_iter()
        .filter(|(_, books)| books.len() > 1)
        .map(|(content, mut books)| {
            books.sort_by(|a, b| {
                b.views()
                    .cmp(&a.views())
                    .then_with(|| b.workbook.updated.cmp(&a.workbook.updated))
                    .then_with(|| a.workbook.id.cmp(&b.workbook.id))
            });
            Copies {
                content: content.to_owned(),
                keep: books[0].workbook.id.clone(),
                copies: books[1..].iter().map(|b| b.workbook.id.clone()).collect(),
            }
        })
        .collect();
    out.sort_by(|a, b| {
        b.copies
            .len()
            .cmp(&a.copies.len())
            .then_with(|| a.keep.cmp(&b.keep))
    });
    out
}

/// Two workbooks alike enough to be one report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NearPair {
    /// One workbook (inventory id).
    pub a: String,
    /// The other.
    pub b: String,
    /// The share of the fingerprints of what they draw, compute, read and lay out that both
    /// have, in percent.
    pub structure: usize,
    /// Those fingerprints both have.
    pub shared: usize,
    /// The share of their worksheet names both have, in percent.
    pub names: usize,
}

/// A family of near-duplicates and what to decide for it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Family {
    /// The workbooks, by inventory id, sorted.
    pub workbooks: Vec<String>,
    /// The pairs that joined them.
    pub pairs: Vec<NearPair>,
    /// Whether every workbook reads the same data (one data cluster).
    pub same_data: bool,
    /// What a person decides.
    pub decision: String,
}

/// The pairs of representatives alike by structure and names, from the similar pairs of the
/// pattern index of the representatives ([`index::similar`]; `slugs` names each slug's book).
/// Kept from [`NEAR_REVIEW`] up, with [`NEAR_MIN_SHARED`] fingerprints; `all` keeps every
/// pair the index proposes, for calibrating them.
pub fn near_pairs(
    books: &[Book<'_>],
    similar: &[index::Similar],
    slugs: &BTreeMap<&str, usize>,
    all: bool,
) -> Vec<NearPair> {
    let names: Vec<BTreeSet<&str>> = books.iter().map(Book::sheet_names).collect();
    let mut out = Vec::new();
    for pair in similar {
        if !all && (pair.percent < NEAR_REVIEW || pair.shared < NEAR_MIN_SHARED) {
            continue;
        }
        let (Some(a), Some(b)) = (slugs.get(pair.a.as_str()), slugs.get(pair.b.as_str())) else {
            continue;
        };
        let common = names[*a].intersection(&names[*b]).count();
        let either = names[*a].union(&names[*b]).count();
        let name_share = (common * 100).checked_div(either).unwrap_or(0);
        let (a, b) = (&books[*a].workbook.id, &books[*b].workbook.id);
        let (a, b) = if a <= b { (a, b) } else { (b, a) };
        out.push(NearPair {
            a: a.clone(),
            b: b.clone(),
            structure: pair.percent,
            shared: pair.shared,
            names: name_share,
        });
    }
    out
}

/// The families the pairs join, with their decision; `cluster_of` gives a book's data cluster
/// by inventory id.
pub fn families(pairs: &[NearPair], cluster_of: &BTreeMap<&str, BTreeSet<usize>>) -> Vec<Family> {
    let ids: Vec<&str> = pairs
        .iter()
        .flat_map(|p| [p.a.as_str(), p.b.as_str()])
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let at = |id: &str| ids.binary_search(&id).unwrap_or_default();
    let mut sets = Sets::new(ids.len());
    for pair in pairs {
        sets.union(at(&pair.a), at(&pair.b));
    }
    let mut out: Vec<Family> = sets
        .groups(false)
        .into_iter()
        .map(|members| {
            let workbooks: Vec<String> = members.iter().map(|m| ids[*m].to_owned()).collect();
            let shared: Option<BTreeSet<usize>> = workbooks.iter().fold(None, |acc, id| {
                let mine = cluster_of.get(id.as_str()).cloned().unwrap_or_default();
                Some(match acc {
                    None => mine,
                    Some(acc) => acc.intersection(&mine).copied().collect(),
                })
            });
            let same_data = shared.is_some_and(|s| !s.is_empty());
            let decision = if same_data {
                "same report on the same data: migrate the most complete once; retire the others"
            } else {
                "same report on different data: one app, parameterised by its data source"
            };
            let pairs = pairs
                .iter()
                .filter(|p| workbooks.binary_search(&p.a).is_ok())
                .cloned()
                .collect();
            Family {
                workbooks,
                pairs,
                same_data,
                decision: decision.to_owned(),
            }
        })
        .collect();
    out.sort_by(|a, b| {
        b.workbooks
            .len()
            .cmp(&a.workbooks.len())
            .then_with(|| a.workbooks.cmp(&b.workbooks))
    });
    out
}

/// Workbooks joined by shared data: two are in one cluster when they read the same data, or
/// both share data with a third. One semantic model serves a cluster (D6).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DataCluster {
    /// The workbooks, by inventory id, sorted.
    pub workbooks: Vec<String>,
    /// The distinct data they share, each staged once.
    pub shared: usize,
    /// The data sources that read it (one per workbook and data source).
    pub sources: usize,
    /// What matched: `extract` (the same packaged extract), `connection` (the same connection
    /// and columns), `published` (the same published data source).
    pub by: Vec<String>,
    /// Bytes of packaged extracts, counting each distinct extract once.
    pub extract_bytes: u64,
}

/// Shared data over the representatives, and what sharing saves (architecture, D6).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SharedData {
    /// Data sources read by the representatives' worksheets.
    pub sources: usize,
    /// Of them, those with nothing to match on (no packaged extract, no connection, no published
    /// data source): each is its own.
    pub unidentified: usize,
    /// Clusters of two or more workbooks, most workbooks first.
    pub clusters: Vec<DataCluster>,
    /// Staged copies without sharing (one per workbook and data source) and with it (one per
    /// cluster of data sources).
    pub staging: Saving,
    /// Semantic models without sharing (one per workbook) and with it (one per set of workbooks
    /// joined by shared data).
    pub models: Saving,
    /// Extract bytes staged without sharing and with it.
    pub extract_bytes: Saving,
    /// Groups of data sources with the same columns but different data (in different clusters):
    /// one model over a parameterised source is possible; not merged.
    pub same_schema_only: usize,
}

/// A count before and after.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Saving {
    /// Without sharing.
    pub without: u64,
    /// With sharing.
    pub with: u64,
}

/// The shared data of `books`, and each book's data clusters (by inventory id; clusters are
/// numbered over every data source, shared or not).
pub fn shared_data(books: &[Book<'_>]) -> (SharedData, BTreeMap<String, BTreeSet<usize>>) {
    let units: Vec<(usize, &super::profile::DataIdentity)> = books
        .iter()
        .enumerate()
        .flat_map(|(i, b)| b.profile.data.iter().map(move |d| (i, d)))
        .collect();
    let mut sets = Sets::new(units.len());
    let mut first: BTreeMap<String, usize> = BTreeMap::new();
    let mut unidentified = 0;
    for (u, (_, d)) in units.iter().enumerate() {
        let mut keys = Vec::new();
        if let Some(x) = &d.extract {
            keys.push(format!("extract {x}"));
        }
        if let Some(c) = &d.connection {
            keys.push(format!("connection {c} {}", d.schema));
        }
        if let Some(p) = &d.published {
            keys.push(format!("published {p}"));
        }
        if keys.is_empty() {
            unidentified += 1;
        }
        for key in keys {
            match first.get(&key) {
                Some(other) => sets.union(*other, u),
                None => {
                    first.insert(key, u);
                }
            }
        }
    }
    let groups = sets.groups(true);
    let mut cluster_of: BTreeMap<String, BTreeSet<usize>> = BTreeMap::new();
    let mut extract_without = 0;
    let mut extract_with = 0;
    let mut book_sets = Sets::new(books.len());
    // Each shared datum as a cluster of its own, by one of its workbooks; merged below.
    let mut shared_groups: Vec<(usize, DataCluster)> = Vec::new();
    for (number, group) in groups.iter().enumerate() {
        let mut extracts: BTreeMap<&str, u64> = BTreeMap::new();
        for u in group {
            let (book, d) = units[*u];
            cluster_of
                .entry(books[book].workbook.id.clone())
                .or_default()
                .insert(number);
            book_sets.union(units[group[0]].0, book);
            if let (Some(x), Some(bytes)) = (&d.extract, d.extract_bytes) {
                extract_without += bytes;
                extracts.insert(x, bytes);
            }
        }
        let bytes: u64 = extracts.values().sum();
        extract_with += bytes;
        let workbooks: BTreeSet<&str> = group
            .iter()
            .map(|u| books[units[*u].0].workbook.id.as_str())
            .collect();
        if workbooks.len() < 2 {
            continue;
        }
        let mut by = BTreeSet::new();
        for (kind, key) in [
            (
                "extract",
                (|d: &super::profile::DataIdentity| d.extract.clone()) as fn(&_) -> _,
            ),
            ("connection", |d| {
                d.connection.as_ref().map(|c| format!("{c} {}", d.schema))
            }),
            ("published", |d| d.published.clone()),
        ] {
            let mut seen: BTreeMap<String, BTreeSet<usize>> = BTreeMap::new();
            for u in group {
                if let Some(k) = key(units[*u].1) {
                    seen.entry(k).or_default().insert(units[*u].0);
                }
            }
            if seen.values().any(|b| b.len() > 1) {
                by.insert(kind.to_owned());
            }
        }
        shared_groups.push((
            units[group[0]].0,
            DataCluster {
                workbooks: workbooks.into_iter().map(str::to_owned).collect(),
                shared: 1,
                sources: group.len(),
                by: by.into_iter().collect(),
                extract_bytes: bytes,
            },
        ));
    }
    let mut by_component: BTreeMap<usize, DataCluster> = BTreeMap::new();
    for (book, one) in shared_groups {
        let component = book_sets.find(book);
        let Some(cluster) = by_component.get_mut(&component) else {
            by_component.insert(component, one);
            continue;
        };
        let all: BTreeSet<String> = cluster.workbooks.drain(..).chain(one.workbooks).collect();
        cluster.workbooks = all.into_iter().collect();
        let kinds: BTreeSet<String> = cluster.by.drain(..).chain(one.by).collect();
        cluster.by = kinds.into_iter().collect();
        cluster.shared += 1;
        cluster.sources += one.sources;
        cluster.extract_bytes += one.extract_bytes;
    }
    let mut clusters: Vec<DataCluster> = by_component.into_values().collect();
    clusters.sort_by(|a, b| {
        b.workbooks
            .len()
            .cmp(&a.workbooks.len())
            .then_with(|| a.workbooks.cmp(&b.workbooks))
    });
    let with_data: BTreeSet<usize> = units.iter().map(|(b, _)| *b).collect();
    let models_with = book_sets
        .groups(true)
        .into_iter()
        .filter(|g| g.iter().any(|b| with_data.contains(b)))
        .count();
    let mut schemas: BTreeMap<&str, BTreeSet<usize>> = BTreeMap::new();
    let mut root = Sets::new(units.len());
    for group in &groups {
        for u in group {
            root.union(group[0], *u);
        }
    }
    for (u, (_, d)) in units.iter().enumerate() {
        if d.columns > 0 && !d.schema.is_empty() {
            schemas.entry(&d.schema).or_default().insert(root.find(u));
        }
    }
    let same_schema_only = schemas.values().filter(|c| c.len() > 1).count();
    (
        SharedData {
            sources: units.len(),
            unidentified,
            clusters,
            staging: Saving {
                without: units.len() as u64,
                with: groups.len() as u64,
            },
            models: Saving {
                without: with_data.len() as u64,
                with: models_with as u64,
            },
            extract_bytes: Saving {
                without: extract_without,
                with: extract_with,
            },
            same_schema_only,
        },
        cluster_of,
    )
}

/// One point of the coverage curve.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CoveragePoint {
    /// The number of shapes made composites.
    pub n: usize,
    /// The worksheets they would draw.
    pub worksheets: usize,
    /// As a share of every worksheet, in percent to a tenth.
    pub share: f64,
    /// As a share of the worksheets drawn today (not a placeholder), in percent to a tenth.
    pub drawable_share: f64,
}

/// The coverage curve of one kind of worksheet fingerprint.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Coverage {
    /// The fingerprint kind (`coarse`: the chart's shape; `structural`: the shape and its
    /// encodings).
    pub kind: PatternKind,
    /// Worksheets fingerprinted.
    pub worksheets: usize,
    /// Of them, drawn today (not blocked).
    pub drawable: usize,
    /// Distinct drawable fingerprints.
    pub shapes: usize,
    /// The curve.
    pub points: Vec<CoveragePoint>,
}

/// If the `n` most frequent drawable shapes of `kind` were composites, the share of worksheets
/// they would draw, for each `n` of [`COVERAGE_POINTS`].
pub fn coverage(index: &PatternIndex, kind: PatternKind) -> Coverage {
    let patterns = index.patterns.get(&kind);
    let mut counts: Vec<(usize, &str)> = Vec::new();
    let mut worksheets = 0;
    for (fingerprint, pattern) in patterns.into_iter().flatten() {
        worksheets += pattern.instances.len();
        if !pattern.text.starts_with("blocked=") {
            counts.push((pattern.instances.len(), fingerprint));
        }
    }
    counts.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(b.1)));
    let drawable: usize = counts.iter().map(|c| c.0).sum();
    let tenth = |part: usize, whole: usize| {
        if whole == 0 {
            0.0
        } else {
            (part as f64 * 1000.0 / whole as f64).round() / 10.0
        }
    };
    let points = COVERAGE_POINTS
        .iter()
        .map(|n| {
            let covered: usize = counts.iter().take(*n).map(|c| c.0).sum();
            CoveragePoint {
                n: *n,
                worksheets: covered,
                share: tenth(covered, worksheets),
                drawable_share: tenth(covered, drawable),
            }
        })
        .collect();
    Coverage {
        kind,
        worksheets,
        drawable,
        shapes: counts.len(),
        points,
    }
}

/// How large a wave may be.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WaveLimits {
    /// Workbooks: each is a pull request a person reads.
    pub workbooks: usize,
    /// Worksheets: each is compared with Tableau by a person.
    pub worksheets: usize,
}

impl Default for WaveLimits {
    fn default() -> Self {
        Self {
            workbooks: 12,
            worksheets: 150,
        }
    }
}

/// How much of a workbook the tool handles today, which decides its wave.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Tier {
    /// Every worksheet planned, queried and drawn.
    Ready,
    /// At least half of them.
    Mostly,
    /// Less than half.
    Blocked,
}

impl Tier {
    fn of(ready: usize, worksheets: usize) -> Self {
        if worksheets > 0 && ready == worksheets {
            Self::Ready
        } else if worksheets > 0 && ready * 2 >= worksheets {
            Self::Mostly
        } else {
            Self::Blocked
        }
    }

    /// The tier as the page names it.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Ready => "ready",
            Self::Mostly => "mostly ready",
            Self::Blocked => "blocked",
        }
    }
}

/// A workbook of a wave.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WaveWorkbook {
    /// The inventory id.
    pub id: String,
    /// Its id in the wave's manifest.
    pub manifest_id: String,
    /// Worksheets.
    pub worksheets: usize,
    /// Ready worksheets.
    pub ready: usize,
}

/// One wave: what a team reviews in a week.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Wave {
    /// From 1, in order.
    pub number: usize,
    /// The least ready tier of its workbooks (a wave holds one tier).
    pub tier: Tier,
    /// The workbooks, in order: workbooks that share data or are near-duplicates are together.
    pub workbooks: Vec<WaveWorkbook>,
    /// Worksheets.
    pub worksheets: usize,
    /// Ready worksheets.
    pub ready: usize,
    /// What keeps its other worksheets from being ready: the constructs to fix before it, most
    /// worksheets first.
    pub gates: Vec<ConstructCount>,
}

/// A set of workbooks that go in one wave when they fit: those that share data, and
/// near-duplicates.
struct Unit {
    books: Vec<usize>,
    tier: Tier,
    worksheets: usize,
    ready: usize,
    blockers: usize,
    placeholders: usize,
    views: u64,
}

/// The wave plan over `books` (representatives that were profiled), joined into units by
/// `joins` (pairs of indices into `books`); manifest ids leave room for a `prefix` of that many
/// characters.
pub fn waves(
    books: &[Book<'_>],
    joins: &[(usize, usize)],
    limits: WaveLimits,
    prefix: usize,
) -> Vec<Wave> {
    let mut sets = Sets::new(books.len());
    for (a, b) in joins {
        sets.union(*a, *b);
    }
    let mut units: Vec<Unit> = sets
        .groups(true)
        .into_iter()
        .map(|members| {
            let worksheets: usize = members.iter().map(|m| books[*m].worksheets()).sum();
            let ready: usize = members.iter().map(|m| books[*m].ready()).sum();
            let mut blockers = BTreeSet::new();
            let mut placeholders = 0;
            for m in &members {
                if let Some(s) = books[*m].support() {
                    blockers.extend(s.blockers.keys());
                    placeholders += s.placeholders.values().sum::<usize>();
                }
            }
            Unit {
                tier: Tier::of(ready, worksheets),
                worksheets,
                ready,
                blockers: blockers.len(),
                placeholders,
                views: members.iter().map(|m| books[*m].views()).sum(),
                books: members,
            }
        })
        .collect();
    units.sort_by(|a, b| {
        a.tier
            .cmp(&b.tier)
            .then_with(|| (b.ready * a.worksheets.max(1)).cmp(&(a.ready * b.worksheets.max(1))))
            .then(a.blockers.cmp(&b.blockers))
            .then(a.placeholders.cmp(&b.placeholders))
            .then(b.views.cmp(&a.views))
            .then_with(|| a.books.cmp(&b.books))
    });
    let mut out: Vec<(Tier, Vec<usize>)> = Vec::new();
    let fits = |wave: &[usize], more: &[usize]| {
        let worksheets: usize = wave
            .iter()
            .chain(more)
            .map(|m| books[*m].worksheets())
            .sum();
        wave.len() + more.len() <= limits.workbooks && worksheets <= limits.worksheets
    };
    for unit in units {
        let open = out
            .last_mut()
            .filter(|(tier, wave)| *tier == unit.tier && fits(wave, &unit.books));
        if let Some((_, wave)) = open {
            wave.extend(&unit.books);
            continue;
        }
        // A unit too large for one wave fills consecutive waves of its own.
        let mut members = unit.books;
        members.sort_by(|a, b| {
            let (a, b) = (&books[*a], &books[*b]);
            (b.ready() * a.worksheets().max(1))
                .cmp(&(a.ready() * b.worksheets().max(1)))
                .then_with(|| a.workbook.id.cmp(&b.workbook.id))
        });
        let mut wave: Vec<usize> = Vec::new();
        for member in members {
            if !wave.is_empty() && !fits(&wave, &[member]) {
                out.push((unit.tier, std::mem::take(&mut wave)));
            }
            wave.push(member);
        }
        out.push((unit.tier, wave));
    }
    let ids = manifest_ids(books, prefix);
    out.into_iter()
        .enumerate()
        .map(|(i, (tier, members))| {
            let mut gates: BTreeMap<&str, (usize, usize)> = BTreeMap::new();
            for m in &members {
                for (key, n) in books[*m]
                    .support()
                    .map(|s| &s.blockers)
                    .into_iter()
                    .flatten()
                {
                    let entry = gates.entry(key).or_default();
                    entry.0 += n;
                    entry.1 += 1;
                }
            }
            Wave {
                number: i + 1,
                tier,
                worksheets: members.iter().map(|m| books[*m].worksheets()).sum(),
                ready: members.iter().map(|m| books[*m].ready()).sum(),
                workbooks: members
                    .iter()
                    .map(|m| WaveWorkbook {
                        id: books[*m].workbook.id.clone(),
                        manifest_id: ids[*m].clone(),
                        worksheets: books[*m].worksheets(),
                        ready: books[*m].ready(),
                    })
                    .collect(),
                gates: ranked(gates),
            }
        })
        .collect()
}

/// Constructs by worksheets then workbooks, as the portfolio ranks them; keys are
/// `<lane> <construct>`.
pub fn ranked(counts: BTreeMap<&str, (usize, usize)>) -> Vec<ConstructCount> {
    let mut out: Vec<ConstructCount> = counts
        .into_iter()
        .map(|(key, (count, workbooks))| {
            let (lane, construct) = key.split_once(' ').unwrap_or(("", key));
            ConstructCount {
                lane: lane.to_owned(),
                construct: construct.to_owned(),
                count,
                workbooks,
            }
        })
        .collect();
    out.sort_by(|a, b| {
        b.count
            .cmp(&a.count)
            .then(b.workbooks.cmp(&a.workbooks))
            .then_with(|| a.lane.cmp(&b.lane))
            .then_with(|| a.construct.cmp(&b.construct))
    });
    out
}

/// Longest manifest id without a prefix: a staging id has at most 40 characters, and a suffix may
/// be added.
pub const MAX_ID: usize = rfm_fabric::stage::MAX_STAGING_ID - 4;

/// Shortest a manifest id is cut to, to leave room for a staging or model prefix.
pub const MIN_ID: usize = 8;

/// Each book's id in a manifest, from its file's name: lowercase letters, digits and single
/// underscores, starting with a letter, unique over the portfolio (a suffix `_2`, `_3`, …), and
/// short enough that `prefix` more characters (the longest staging or model prefix) still make
/// a valid staging id.
pub fn manifest_ids(books: &[Book<'_>], prefix: usize) -> Vec<String> {
    let most = MAX_ID.saturating_sub(prefix).max(MIN_ID);
    let mut used: BTreeSet<String> = BTreeSet::new();
    books
        .iter()
        .map(|book| {
            let file = book
                .workbook
                .file
                .rsplit('/')
                .next()
                .unwrap_or(&book.workbook.file);
            let stem = file.rsplit_once('.').map_or(file, |(stem, _)| stem);
            let mut base = String::new();
            for c in stem.chars().flat_map(char::to_lowercase) {
                if c.is_ascii_lowercase() || c.is_ascii_digit() {
                    base.push(c);
                } else if !base.is_empty() && !base.ends_with('_') {
                    base.push('_');
                }
            }
            if !base.starts_with(|c: char| c.is_ascii_lowercase()) {
                base.insert_str(0, "w_");
            }
            base.truncate(most);
            let base = base.trim_end_matches('_').to_owned();
            let mut id = base.clone();
            let mut n = 1;
            while !used.insert(id.clone()) {
                n += 1;
                id = format!("{base}_{n}");
            }
            id
        })
        .collect()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::organize::profile::DataIdentity;
    use rfm_ir::catalog::{
        CATALOG_VERSION, CatalogEntry, CatalogSource, Fingerprints, Generation, LifecycleState,
        Support, Verdict, WorksheetFingerprint,
    };
    use rfm_ir::gates::ToolIdentity;

    fn workbook(id: &str) -> InventoryWorkbook {
        InventoryWorkbook {
            id: id.to_owned(),
            file: format!("{id}.twbx"),
            name: None,
            project: None,
            owner: None,
            view: None,
            published: None,
            updated: None,
            usage: None,
            data_sources: Vec::new(),
            file_sha256: None,
        }
    }

    pub(crate) fn data(
        extract: Option<&str>,
        connection: Option<&str>,
        schema: &str,
    ) -> DataIdentity {
        DataIdentity {
            source: "ds".into(),
            class: "federated".into(),
            columns: 5,
            schema: schema.into(),
            connection: connection.map(str::to_owned),
            published: None,
            extract: extract.map(str::to_owned),
            extract_bytes: extract.map(|_| 100),
        }
    }

    /// A profile of `worksheets` worksheets, `ready` of them ready, the rest blocked by
    /// `blocker`.
    pub(crate) fn profile(
        content: &str,
        worksheets: usize,
        ready: usize,
        blocker: &str,
        sources: Vec<DataIdentity>,
    ) -> Profile {
        let mut blockers = BTreeMap::new();
        if ready < worksheets {
            blockers.insert(blocker.to_owned(), worksheets - ready);
        }
        Profile {
            version: 1,
            key: String::new(),
            id: String::new(),
            file: String::new(),
            seconds: 0.0,
            error: None,
            entry: Some(CatalogEntry {
                version: CATALOG_VERSION,
                upgraded: None,
                slug: content.into(),
                title: content.into(),
                state: LifecycleState::Profiled,
                verdict: Verdict::NotRun,
                source: CatalogSource {
                    workbook: format!("{content}.twbx"),
                    content_sha256: Some(content.into()),
                    file_sha256: None,
                    view: None,
                },
                generation: Generation {
                    tool: ToolIdentity {
                        version: "0".into(),
                        commit: "0".into(),
                    },
                    library: None,
                    baseline: None,
                    merge: None,
                },
                data: None,
                gates: Vec::new(),
                not_evaluated: Vec::new(),
                support: Some(Support {
                    worksheets,
                    planned: worksheets,
                    with_query: worksheets,
                    drawn: ready,
                    dashboards: 1,
                    layers: BTreeMap::new(),
                    placeholders: BTreeMap::new(),
                    ready: Some(ready),
                    blockers,
                }),
                fingerprints: Fingerprints {
                    scheme: crate::fingerprint::SCHEME,
                    vocabulary: crate::fingerprint::VOCABULARY,
                    worksheets: (0..worksheets)
                        .map(|i| WorksheetFingerprint {
                            worksheet: format!("Sheet {i}"),
                            structural: format!("s{i}"),
                            structural_text: String::new(),
                            coarse: format!("c{i}"),
                            coarse_text: String::new(),
                            component: None,
                        })
                        .collect(),
                    calcs: Vec::new(),
                    patterns: Vec::new(),
                },
            }),
            data: sources,
        }
    }

    fn books<'a>(workbooks: &'a [InventoryWorkbook], profiles: &'a [Profile]) -> Vec<Book<'a>> {
        workbooks
            .iter()
            .zip(profiles)
            .map(|(workbook, profile)| Book {
                workbook,
                profile,
                slug: None,
            })
            .collect()
    }

    #[test]
    fn copies_keep_the_most_viewed_and_shared_data_counts_what_it_saves() {
        let mut workbooks: Vec<InventoryWorkbook> = ["a", "b", "c", "d"].map(workbook).to_vec();
        workbooks[1].usage = Some(rfm_ir::organize::Usage {
            views: 9,
            window_days: None,
            last_viewed: None,
        });
        let profiles = vec![
            profile("x", 2, 2, "", vec![data(Some("e1"), None, "s1")]),
            profile("x", 2, 2, "", vec![data(Some("e1"), None, "s1")]),
            // The same connection and columns as d, another extract: one cluster through d.
            profile(
                "y",
                3,
                1,
                "data parameter",
                vec![data(Some("e1"), Some("k"), "s1")],
            ),
            profile(
                "z",
                1,
                0,
                "drawing mark",
                vec![data(None, Some("k"), "s1"), data(None, None, "s9")],
            ),
        ];
        let all = books(&workbooks, &profiles);
        let copies = copies(&all);
        assert_eq!(copies.len(), 1);
        assert_eq!(
            (copies[0].keep.as_str(), copies[0].copies.clone()),
            ("b", vec!["a".to_owned()])
        );

        let reps: Vec<Book<'_>> = all
            .iter()
            .copied()
            .filter(|b| b.workbook.id != "a")
            .collect();
        let (shared, cluster_of) = shared_data(&reps);
        assert_eq!(shared.sources, 4);
        assert_eq!(shared.unidentified, 1);
        assert_eq!(shared.clusters.len(), 1);
        assert_eq!(shared.clusters[0].workbooks, ["b", "c", "d"]);
        assert_eq!(shared.clusters[0].by, ["connection", "extract"]);
        assert_eq!(
            shared.staging,
            Saving {
                without: 4,
                with: 2
            }
        );
        assert_eq!(
            shared.models,
            Saving {
                without: 3,
                with: 1
            }
        );
        assert_eq!(
            shared.extract_bytes,
            Saving {
                without: 200,
                with: 100
            }
        );
        assert_eq!(cluster_of["b"], cluster_of["c"]);
    }

    #[test]
    fn near_duplicates_ignore_renamed_sheets_and_weaker_pairs_are_kept_for_review() {
        let workbooks: Vec<InventoryWorkbook> = ["a", "b", "c"].map(workbook).to_vec();
        let mut profiles = vec![profile("a", 4, 4, "", Vec::new()); 3];
        // b is a with every sheet renamed.
        if let Some(entry) = profiles[1].entry.as_mut() {
            for w in &mut entry.fingerprints.worksheets {
                w.worksheet = format!("Renamed {}", w.worksheet);
            }
        }
        let all = books(&workbooks, &profiles);
        let slugs: BTreeMap<&str, usize> = [("a", 0), ("b", 1), ("c", 2)].into();
        let similar = |a: &str, b: &str, shared: usize, union: usize| index::Similar {
            a: a.into(),
            b: b.into(),
            shared,
            union,
            percent: shared * 100 / union,
        };
        let pairs = near_pairs(
            &all,
            &[
                similar("a", "b", 10, 10),
                similar("a", "c", 5, 11),
                // Alike, but by too few fingerprints to say.
                similar("b", "c", 3, 4),
                similar("a", "c", 2, 10),
            ],
            &slugs,
            false,
        );
        let found: Vec<(&str, &str, usize, usize)> = pairs
            .iter()
            .map(|p| (p.a.as_str(), p.b.as_str(), p.structure, p.names))
            .collect();
        assert_eq!(found, [("a", "b", 100, 0), ("a", "c", 45, 100)]);
        assert!(
            found[0].2 >= NEAR_STRUCTURE && (NEAR_REVIEW..NEAR_STRUCTURE).contains(&found[1].2)
        );
    }

    #[test]
    fn workbooks_sharing_two_data_sources_are_one_cluster() {
        let workbooks: Vec<InventoryWorkbook> = ["a", "b"].map(workbook).to_vec();
        let both = || vec![data(Some("e1"), None, "s1"), data(Some("e2"), None, "s2")];
        let profiles = vec![
            profile("a", 1, 1, "", both()),
            profile("b", 1, 1, "", both()),
        ];
        let (shared, _) = shared_data(&books(&workbooks, &profiles));
        assert_eq!(shared.clusters.len(), 1);
        assert_eq!(
            (shared.clusters[0].shared, shared.clusters[0].sources),
            (2, 4)
        );
        assert_eq!((shared.staging.with, shared.models.with), (2, 1));
    }

    #[test]
    fn waves_put_ready_work_first_keep_shared_data_together_and_respect_the_limits() {
        let workbooks: Vec<InventoryWorkbook> =
            ["r1", "r2", "r3", "m1", "b1", "b2"].map(workbook).to_vec();
        let profiles = vec![
            profile("r1", 4, 4, "", Vec::new()),
            profile("r2", 4, 4, "", Vec::new()),
            profile("r3", 4, 4, "", Vec::new()),
            profile("m1", 4, 3, "data parameter", Vec::new()),
            profile("b1", 4, 1, "drawing mark", Vec::new()),
            profile("b2", 2, 0, "drawing mark", Vec::new()),
        ];
        let all = books(&workbooks, &profiles);
        let limits = WaveLimits {
            workbooks: 2,
            worksheets: 100,
        };
        // r1 and r3 share data; b1 and b2 are near-duplicates.
        let waves = waves(&all, &[(0, 2), (4, 5)], limits, 0);
        let plan: Vec<(Tier, Vec<&str>)> = waves
            .iter()
            .map(|w| (w.tier, w.workbooks.iter().map(|b| b.id.as_str()).collect()))
            .collect();
        assert_eq!(
            plan,
            [
                (Tier::Ready, vec!["r1", "r3"]),
                (Tier::Ready, vec!["r2"]),
                (Tier::Mostly, vec!["m1"]),
                (Tier::Blocked, vec!["b1", "b2"]),
            ]
        );
        assert!(waves[0].gates.is_empty());
        let gate = &waves[3].gates[0];
        assert_eq!(
            (
                gate.lane.as_str(),
                gate.construct.as_str(),
                gate.count,
                gate.workbooks
            ),
            ("drawing", "mark", 5, 2)
        );

        // A unit larger than a wave fills waves of its own, in order.
        let small = WaveLimits {
            workbooks: 12,
            worksheets: 6,
        };
        let waves = super::waves(&all[..3], &[(0, 1), (1, 2)], small, 0);
        let sizes: Vec<usize> = waves.iter().map(|w| w.worksheets).collect();
        assert_eq!(sizes, [4, 4, 4]);
    }

    #[test]
    fn manifest_ids_are_valid_staging_ids_and_unique() {
        let mut a = workbook("1");
        a.file = "dir/2024 Sales — Q1 (final).twbx".into();
        let mut b = workbook("2");
        b.file = "other/2024 sales q1 FINAL.twbx".into();
        let mut c = workbook("3");
        c.file = format!("{}.twb", "Long name ".repeat(10));
        let mut d = workbook("4");
        d.file = format!("{}.twbx", "Long name ".repeat(10));
        let profiles = vec![profile("p", 1, 1, "", Vec::new()); 4];
        let workbooks = [a, b, c, d];
        let ids = manifest_ids(&books(&workbooks, &profiles), 0);
        assert_eq!(ids[0], "w_2024_sales_q1_final");
        assert_eq!(ids[1], "w_2024_sales_q1_final_2");
        assert!(ids[2].len() <= MAX_ID && !ids[2].ends_with('_'));
        for id in &ids {
            assert!(rfm_fabric::stage::validate_staging_id(id).is_ok(), "{id}");
        }
        // A prefix shortens the ids so that the prefixed staging and model ids are still valid.
        let prefix = "rfm_waves_model_";
        let ids = manifest_ids(&books(&workbooks, &profiles), prefix.len());
        assert_eq!(ids[0], "w_2024_sales_q1_fina");
        assert_eq!(ids[1], "w_2024_sales_q1_fina_2");
        assert_eq!(ids[3], format!("{}_2", ids[2]));
        for id in &ids {
            let prefixed = format!("{prefix}{id}");
            assert!(
                rfm_fabric::stage::validate_staging_id(&prefixed).is_ok()
                    && rfm_fabric::stage::validate_model_id(&prefixed).is_ok(),
                "{prefixed}"
            );
        }
    }
}
