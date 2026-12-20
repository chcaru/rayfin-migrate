//! `rayfin-migrate fleet`: the pattern index of a fleet (architecture section 11).
//!
//! - `fleet profile` fingerprints workbooks offline, without a capture or a landing, and writes
//!   one catalog entry each (state `profiled`) under `<out>/catalog/`, so a corpus can be measured
//!   before it is migrated.
//! - `fleet index` builds or refreshes the index of a fleet's catalog (a cache keyed on each
//!   entry's content) and prints the ranked clusters: the backlog of promotion candidates.
//! - `fleet decide` records a decision on a cluster under `patterns/decisions/`, so that it is
//!   not proposed again.
//! - `fleet propose` writes a promotion proposal for a cluster (its instances, what varies, two
//!   instances' generated code) for the people who decide.
//! - `fleet upgrade` brings a fleet's shared files, catalog and library copy to what this tool
//!   creates, merged three ways with the fleet's own changes, on the branch `upgrade/fleet`
//!   (architecture section 10).
//! - `fleet run` runs every workbook of a manifest through `run` and writes one portfolio
//!   summary (see `fleet_run`).
//! - `fleet library` converts a fleet between a copy of the component library and a pinned
//!   version of the published package, on the branch `upgrade/library`.
//! - `fleet affected` names the apps a library change reaches, and writes the subset of a batch
//!   manifest that re-gates exactly them.
//! - `fleet organize` profiles a portfolio offline and reports its copies, shared data, reuse
//!   and wave plan (see `fleet_organize`).
//! - `fleet truth` fills in what each row of a truth table was judged on, and lists the rows a
//!   census of main would judge on something else: the rerun list after a merge
//!   (`rfm_run::judged`).

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context as _, bail};
use rfm_ir::catalog::{DECISION_VERSION, Decision, PatternDecision, PatternKind};
use rfm_ir::gates::ToolIdentity;
use rfm_run::affected::Kit;
use rfm_run::git::Git;
use rfm_run::index::{self, Backlog};
use rfm_run::library::{Convert, Library, Registry};
use rfm_run::{fleet, upgrade};
use rfm_validate::gates::toolchain::NodeToolchain;
use serde::Serialize;

/// Arguments of `fleet`.
#[derive(Debug, clap::Args)]
pub struct Args {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, clap::Subcommand)]
enum Command {
    /// Fingerprint workbooks offline and write their catalog entries (state `profiled`).
    Profile(ProfileArgs),
    /// Build or refresh a fleet's pattern index and print the ranked promotion candidates.
    Index(IndexArgs),
    /// Record a decision on a cluster, so that it is not proposed again.
    Decide(DecideArgs),
    /// Write a promotion proposal for a cluster: its instances, what varies, two instances' code.
    Propose(ProposeArgs),
    /// Bring a fleet's shared files, catalog and library copy to this tool's, on a branch.
    Upgrade(UpgradeArgs),
    /// Run every workbook of a manifest through `run` and write one portfolio summary.
    Run(crate::fleet_run::Args),
    /// Convert a fleet between a copy of the component library and a pinned published package.
    Library(LibraryArgs),
    /// The apps a change to the component library affects, and a batch manifest of exactly them.
    Affected(AffectedArgs),
    /// Profile a portfolio offline: copies, shared data, reuse and a wave plan of manifests.
    Organize(crate::fleet_organize::Args),
    /// Profile one workbook into a file (the child process of `fleet organize`).
    #[command(hide = true)]
    OrganizeProfile(crate::fleet_organize::ProfileArgs),
    /// Fill in what each truth row was judged on, or list the rows main would judge otherwise.
    Truth(TruthArgs),
}

/// Arguments of `fleet truth`.
#[derive(Debug, clap::Args)]
struct TruthArgs {
    /// The truth file: an array of rows, or a batch's `truth.json`.
    truth: PathBuf,
    /// Fill each row's `judged` from its run (the row's `run`, relative to this directory) and
    /// write the truth file to `--out`.
    #[arg(long, value_name = "ROOT", requires = "out", conflicts_with = "stale")]
    fill: Option<PathBuf>,
    /// Where to write the filled truth file.
    #[arg(long, value_name = "FILE", requires = "fill")]
    out: Option<PathBuf>,
    /// The census of a tool (`<TOOL>=<CENSUS_RUNS>`): a row of that tool whose run's scorecard
    /// has no prints takes its query and model from it. Repeatable.
    #[arg(long, value_name = "TOOL=CENSUS_RUNS", requires = "fill", value_parser = parse_census)]
    census: Vec<(String, PathBuf)>,
    /// List the rows that a census of main (its `runs` directory, `cargo xtask census run`)
    /// would judge on something else, or whose parts are unknown, by workbook.
    #[arg(long, value_name = "CENSUS_RUNS", required_unless_present = "fill")]
    stale: Option<PathBuf>,
    /// A directory of captures (`<workbook>.json`) a rerun would use; compares each row's
    /// capture too. Repeatable; the first that holds a workbook's capture wins.
    #[arg(long, value_name = "DIR", requires = "stale")]
    captures: Vec<PathBuf>,
}

/// Arguments of `fleet library`.
#[derive(Debug, clap::Args)]
struct LibraryArgs {
    /// The fleet checkout (clean, with a `main` branch).
    fleet: PathBuf,
    /// The mode to convert to.
    #[arg(long, value_parser = ["copy", "registry"])]
    to: String,
    /// The published package, scoped (`@<owner>/<name>`), in registry mode.
    #[arg(long, required_if_eq("to", "registry"))]
    package: Option<String>,
    /// The registry the package's scope is read from, in registry mode.
    #[arg(long, default_value = "https://npm.pkg.github.com")]
    registry: String,
    /// Do not check that the installed package is the copy's build (for a registry that serves a
    /// different build of the same version on purpose: never, in practice).
    #[arg(long)]
    no_verify: bool,
}

/// Arguments of `fleet affected`.
#[derive(Debug, clap::Args)]
struct AffectedArgs {
    /// The fleet checkout.
    fleet: PathBuf,
    /// The library change, `<from>..<to>`: each a fleet revision (its `packages/kit`) or a
    /// directory holding the package (`package.json`, `src/`, `dist/`).
    #[arg(long, value_name = "FROM..TO")]
    library: String,
    /// The fleet revision whose apps are read.
    #[arg(long, value_name = "REV", default_value = "main")]
    apps: String,
    /// A batch manifest (`fleet run`) listing the fleet's workbooks: write the subset of it that
    /// the change affects to `--out`.
    #[arg(long, value_name = "FILE", requires = "out")]
    manifest: Option<PathBuf>,
    /// Where to write the subset manifest.
    #[arg(long, value_name = "FILE", requires = "manifest")]
    out: Option<PathBuf>,
}

/// Arguments of `fleet profile`.
#[derive(Debug, clap::Args)]
struct ProfileArgs {
    /// The workbooks (.twb or .twbx).
    #[arg(required = true)]
    workbooks: Vec<PathBuf>,
    /// The directory to write `catalog/<slug>.yaml` into (a fleet checkout or a scratch
    /// directory).
    #[arg(long, value_name = "DIR")]
    out: PathBuf,
}

/// Arguments of `fleet index`.
#[derive(Debug, clap::Args)]
struct IndexArgs {
    /// The fleet checkout (or any directory with a `catalog/`).
    fleet: PathBuf,
    /// The cache file. Defaults to `.git/rayfin-migrate/pattern-index.json` in the fleet, when it
    /// is a git checkout.
    #[arg(long, value_name = "FILE", conflicts_with = "rebuild")]
    cache: Option<PathBuf>,
    /// Ignore and do not write the cache: index every entry from scratch.
    #[arg(long)]
    rebuild: bool,
    /// How many candidates to print.
    #[arg(long, default_value_t = 20)]
    top: usize,
    /// The directory of the fleet's workbooks: an entry whose fingerprints are of another scheme
    /// or vocabulary is profiled again from its workbook here (found by content digest) instead
    /// of being set aside. The catalog is not changed.
    #[arg(long, value_name = "DIR")]
    workbooks: Option<PathBuf>,
}

/// Arguments of `fleet decide`.
#[derive(Debug, clap::Args)]
#[command(group(clap::ArgGroup::new("outcome").required(true).args(["promote", "reject", "defer"])))]
struct DecideArgs {
    /// The fleet checkout.
    fleet: PathBuf,
    /// The kind of fingerprint: workbook, dataSource, dashboard, zoneGroup, structural, coarse,
    /// calc or style.
    #[arg(long, value_parser = parse_kind)]
    kind: PatternKind,
    /// The fingerprint, as `fleet index` prints it.
    #[arg(long)]
    fingerprint: String,
    /// Promoted into a component: `<component>@<version>`.
    #[arg(long, value_name = "COMPONENT@VERSION")]
    promote: Option<String>,
    /// Rejected, for this reason.
    #[arg(long, value_name = "REASON")]
    reject: Option<String>,
    /// Deferred until the cluster has this many instances.
    #[arg(long, value_name = "COUNT")]
    defer: Option<usize>,
    /// A note for the people who read the decision later.
    #[arg(long)]
    note: Option<String>,
}

/// Arguments of `fleet propose`.
#[derive(Debug, clap::Args)]
struct ProposeArgs {
    /// The fleet checkout.
    fleet: PathBuf,
    /// The kind of fingerprint, as `fleet index` prints it.
    #[arg(long, value_parser = parse_kind)]
    kind: PatternKind,
    /// The fingerprint, as `fleet index` prints it.
    #[arg(long)]
    fingerprint: String,
    /// The proposed component's name. Defaults to the promoted component, if decided.
    #[arg(long)]
    name: Option<String>,
    /// The directory to write `<kind>-<fingerprint>.json` and `.md` into. Defaults to
    /// `patterns/proposals/` in the fleet.
    #[arg(long, value_name = "DIR")]
    out: Option<PathBuf>,
}

/// Arguments of `fleet upgrade`.
#[derive(Debug, clap::Args)]
struct UpgradeArgs {
    /// The fleet checkout (clean, with a `main` branch).
    fleet: PathBuf,
    /// The revision (commit or tree) whose shared files were the tool's untouched template, for a
    /// fleet whose record is missing or wrong. Defaults to the record, then to the first commit
    /// of a fleet made by fleet v0.
    #[arg(long, value_name = "REV")]
    base: Option<String>,
    /// Leave the component library copy (`packages/kit`) as it is.
    #[arg(long)]
    keep_library: bool,
    /// Do not run the fleet's checks (conflicts, typecheck, lint, test, build) on the branch.
    #[arg(long)]
    no_checks: bool,
    /// Write `upgrade.json` and `pull-request.md` into this directory.
    #[arg(long, value_name = "DIR")]
    out: Option<PathBuf>,
}

fn parse_kind(text: &str) -> Result<PatternKind, String> {
    PatternKind::ALL
        .into_iter()
        .find(|k| k.as_str() == text)
        .ok_or_else(|| {
            let kinds: Vec<&str> = PatternKind::ALL.iter().map(|k| k.as_str()).collect();
            format!("`{text}` is not one of {}", kinds.join(", "))
        })
}

pub fn run(args: &Args) -> anyhow::Result<ExitCode> {
    let done = match &args.command {
        Command::Profile(args) => profile(args),
        Command::Index(args) => index(args),
        Command::Decide(args) => decide(args),
        Command::Propose(args) => propose(args),
        Command::Upgrade(args) => upgrade(args),
        Command::Library(args) => library(args),
        Command::Affected(args) => affected(args),
        Command::Organize(args) => crate::fleet_organize::run(args),
        Command::OrganizeProfile(args) => crate::fleet_organize::profile(args),
        Command::Truth(args) => truth(args),
        Command::Run(args) => return crate::fleet_run::run(args),
    };
    done.map(|()| ExitCode::SUCCESS)
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Profiled {
    workbook: String,
    slug: String,
    entry: String,
    worksheets: usize,
    calcs: usize,
}

fn profile(args: &ProfileArgs) -> anyhow::Result<()> {
    let tool = ToolIdentity {
        version: env!("CARGO_PKG_VERSION").to_owned(),
        commit: crate::run::BUILD_COMMIT.to_owned(),
    };
    let mut out = Vec::new();
    let mut slugs = std::collections::BTreeSet::new();
    for workbook in &args.workbooks {
        let entry = index::profile(workbook, tool.clone())
            .with_context(|| format!("cannot profile {}", workbook.display()))?;
        if !slugs.insert(entry.slug.clone()) {
            bail!(
                "two workbooks have the slug `{}`; profile them into different directories",
                entry.slug
            );
        }
        let relative = format!("catalog/{}.yaml", entry.slug);
        let text = entry.to_yaml()?;
        rfm_run::util::write(&rfm_run::util::join(&args.out, &relative), text)?;
        eprintln!(
            "{}: {} worksheets, {} calculations",
            entry.slug,
            entry.fingerprints.worksheets.len(),
            entry.fingerprints.calcs.len()
        );
        out.push(Profiled {
            workbook: rfm_run::util::file_name(workbook),
            slug: entry.slug.clone(),
            entry: relative,
            worksheets: entry.fingerprints.worksheets.len(),
            calcs: entry.fingerprints.calcs.len(),
        });
    }
    crate::print_json(&out)
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Indexed {
    entries: usize,
    parsed: usize,
    reused: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    rebuilt: Option<String>,
    /// The fingerprint scheme and vocabulary the index compares.
    scheme: u32,
    vocabulary: u32,
    /// Entries of another scheme or vocabulary indexed from their workbooks profiled again.
    reprofiled: usize,
    /// Entries of another scheme or vocabulary set aside (each in `skipped`, saying why).
    set_aside: usize,
    skipped: Vec<Skipped>,
    clusters: usize,
    #[serde(flatten)]
    backlog: Backlog,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Skipped {
    file: String,
    reason: String,
}

fn index(args: &IndexArgs) -> anyhow::Result<()> {
    let cache = if args.rebuild {
        None
    } else {
        args.cache
            .clone()
            .or_else(|| index::default_cache(&args.fleet))
    };
    let tool = ToolIdentity {
        version: env!("CARGO_PKG_VERSION").to_owned(),
        commit: crate::run::BUILD_COMMIT.to_owned(),
    };
    let profiler = |workbook: &Path| {
        index::profile(workbook, tool.clone())
            .map(|entry| entry.fingerprints)
            .map_err(|e| e.to_string())
    };
    let refreshed = match &args.workbooks {
        Some(dir) => {
            let reprofile = index::Reprofile::new(dir, &profiler);
            index::refresh_with(&args.fleet, cache.as_deref(), &reprofile)?
        }
        None => index::refresh(&args.fleet, cache.as_deref())?,
    };
    let decisions = index::decisions(&args.fleet)?;
    let mut backlog = index::backlog(&refreshed.index, &decisions);
    let clusters = backlog.candidates.len();
    backlog.candidates.truncate(args.top);
    backlog.similar.truncate(args.top);
    let skipped: Vec<Skipped> = refreshed
        .cache
        .files
        .iter()
        .filter_map(|(file, c)| {
            c.skipped.as_ref().map(|reason| Skipped {
                file: format!("catalog/{file}"),
                reason: reason.clone(),
            })
        })
        .collect();
    for s in &skipped {
        eprintln!("not indexed: {}: {}", s.file, s.reason);
    }
    let set_aside = refreshed.set_aside().len();
    let reprofiled = refreshed.reprofiled_total();
    eprintln!(
        "{} entries: {} read, {} from the cache; {reprofiled} profiled again from their \
         workbooks, {set_aside} set aside (fingerprints of another scheme or vocabulary); \
         {clusters} candidate clusters",
        refreshed.cache.files.len(),
        refreshed.parsed.len(),
        refreshed.reused
    );
    crate::print_json(&Indexed {
        entries: refreshed.cache.files.len(),
        parsed: refreshed.parsed.len(),
        reused: refreshed.reused,
        rebuilt: refreshed.rebuilt,
        scheme: rfm_run::fingerprint::SCHEME,
        vocabulary: rfm_run::fingerprint::VOCABULARY,
        reprofiled,
        set_aside,
        skipped,
        clusters,
        backlog,
    })
}

fn decide(args: &DecideArgs) -> anyhow::Result<()> {
    let decision = if let Some(promote) = &args.promote {
        let Some((component, version)) = promote.rsplit_once('@') else {
            bail!("--promote takes <component>@<version>");
        };
        Decision::Promoted {
            component: component.to_owned(),
            version: version.to_owned(),
        }
    } else if let Some(reason) = &args.reject {
        Decision::Rejected {
            reason: reason.clone(),
        }
    } else if let Some(until) = args.defer {
        Decision::Deferred { until }
    } else {
        bail!("pass one of --promote, --reject or --defer");
    };
    let decision = PatternDecision {
        version: DECISION_VERSION,
        kind: args.kind,
        fingerprint: args.fingerprint.clone(),
        decision,
        note: args.note.clone(),
    };
    let path = index::decide(&args.fleet, &decision)?;
    eprintln!("wrote {path}");
    crate::print_json(&decision)
}

fn propose(args: &ProposeArgs) -> anyhow::Result<()> {
    let cache = index::default_cache(&args.fleet);
    let proposal = index::proposal::propose(
        &args.fleet,
        cache.as_deref(),
        args.kind,
        &args.fingerprint,
        args.name.as_deref(),
    )?;
    let dir = args
        .out
        .clone()
        .unwrap_or_else(|| rfm_run::util::join(&args.fleet, index::proposal::PROPOSALS_DIR));
    for path in proposal.write(&dir)? {
        eprintln!("wrote {path}");
    }
    crate::print_json(&proposal)
}

fn upgrade(args: &UpgradeArgs) -> anyhow::Result<()> {
    let packages = crate::assemble::packages_dir()?;
    let toolchain = NodeToolchain::find().map_err(anyhow::Error::msg)?;
    let tool = ToolIdentity {
        version: env!("CARGO_PKG_VERSION").to_owned(),
        commit: crate::run::BUILD_COMMIT.to_owned(),
    };
    let options = upgrade::Options {
        base: args.base.clone(),
        keep_library: args.keep_library,
    };
    let request = upgrade::Request {
        packages: &packages,
        tool: tool.clone(),
        options: &options,
    };
    let root = std::path::absolute(&args.fleet)
        .with_context(|| format!("cannot resolve {}", args.fleet.display()))?;
    let mut result = upgrade::upgrade(&root, &request, &mut |root| {
        fleet::install(root, &toolchain).map(|_| ())
    })?;
    eprintln!(
        "fleet upgrade: {:?}; commits: {}; conflicts: {}; catalog entries upgraded: {}",
        result.outcome,
        result.commits.len(),
        result.conflicts.len(),
        result.catalog.len()
    );
    if !args.no_checks && result.outcome != upgrade::Outcome::UpToDate {
        let started = std::time::Instant::now();
        result.checks = upgrade::checks(&root, &toolchain);
        result
            .seconds
            .insert("checks".to_owned(), rfm_run::util::seconds(started));
        for check in result.checks.iter().filter(|c| !c.passed) {
            eprintln!("fleet check failed: {}", check.name);
        }
    }
    if let Some(out) = &args.out {
        rfm_run::util::write_json(&out.join("upgrade.json"), &result)?;
        rfm_run::util::write(
            &out.join("pull-request.md"),
            upgrade::pull_request(&result, &tool),
        )?;
    }
    crate::print_json(&result)?;
    let failed: Vec<&str> = result
        .checks
        .iter()
        .filter(|c| !c.passed)
        .map(|c| c.name.as_str())
        .collect();
    if !failed.is_empty() {
        anyhow::bail!(
            "{} is written, but the fleet's checks fail on it: {} (unresolved conflicts are \
             listed in .rayfin-migrate/conflicts.json and the pull request text)",
            result.branch,
            failed.join(", ")
        );
    }
    Ok(())
}

fn library(args: &LibraryArgs) -> anyhow::Result<()> {
    let packages = crate::assemble::packages_dir()?;
    let toolchain = NodeToolchain::find().map_err(anyhow::Error::msg)?;
    let to = match (args.to.as_str(), &args.package) {
        ("registry", Some(package)) => Library::Registry(Registry::new(package, &args.registry)?),
        ("registry", None) => bail!("--to registry needs --package @<owner>/<name>"),
        _ => Library::Copy,
    };
    // The kit's commit: that of the checkout the packages are read from.
    let commit = rfm_run::tool_commit(packages.parent());
    let root = std::path::absolute(&args.fleet)
        .with_context(|| format!("cannot resolve {}", args.fleet.display()))?;
    let conversion = rfm_run::library::convert(
        &root,
        &Convert {
            to,
            packages: &packages,
            commit: &commit,
            verify: !args.no_verify,
        },
        &mut |root| fleet::install(root, &toolchain).map(|_| ()),
    )?;
    eprintln!(
        "fleet library: {} -> {}, version {}, {} apps{}",
        conversion.from,
        conversion.to,
        conversion.version,
        conversion.apps.len(),
        conversion
            .branch
            .as_deref()
            .map(|b| format!("; push {b} and open a pull request"))
            .unwrap_or_default()
    );
    crate::print_json(&conversion)
}

/// One side of `--library`: a directory holding the package, or a fleet revision.
fn kit_side(git: &Git, side: &str) -> anyhow::Result<Kit> {
    let path = Path::new(side);
    Ok(if path.is_dir() {
        Kit::dir(path)?
    } else {
        Kit::at(git, side, "packages/kit")?
    })
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct AffectedOutput {
    #[serde(flatten)]
    affected: rfm_run::affected::Affected,
    #[serde(skip_serializing_if = "Option::is_none")]
    manifest: Option<Subset>,
}

/// The subset of a batch manifest written for the affected apps.
#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct Subset {
    /// The manifest written.
    path: String,
    /// Its workbooks, by manifest id, with the app each is.
    workbooks: Vec<(String, String)>,
    /// Affected apps the manifest has no workbook for: not re-gated by this manifest.
    missing: Vec<String>,
    /// Manifest workbooks the fleet's catalog has no entry for.
    unknown: Vec<String>,
}

fn affected(args: &AffectedArgs) -> anyhow::Result<()> {
    let Some((from, to)) = args.library.split_once("..") else {
        bail!("--library is `<from>..<to>`");
    };
    let git = Git::new(&args.fleet);
    let diff = rfm_run::affected::diff(&kit_side(&git, from)?, &kit_side(&git, to)?);
    let affected = rfm_run::affected::affected(&git, &args.apps, diff)?;
    eprintln!(
        "fleet affected: {} exports changed{}; {} apps affected, {} not",
        affected.library.exports.len(),
        affected
            .library
            .everything
            .as_deref()
            .map(|why| format!(" (every export: {why})"))
            .unwrap_or_default(),
        affected.apps.len(),
        affected.unaffected.len()
    );
    let manifest = match (&args.manifest, &args.out) {
        (Some(manifest), Some(out)) => Some(subset(&args.fleet, manifest, out, &affected)?),
        _ => None,
    };
    if let Some(subset) = &manifest {
        for app in &subset.missing {
            eprintln!("warning: {app} is affected and has no workbook in the manifest");
        }
    }
    crate::print_json(&AffectedOutput { affected, manifest })
}

/// Writes the workbooks of `manifest` that are affected apps to `out`, matched on the
/// workbook's content hash; paths relative to the manifest are made absolute when `out` is
/// elsewhere.
fn subset(
    fleet: &Path,
    manifest: &Path,
    out: &Path,
    affected: &rfm_run::affected::Affected,
) -> anyhow::Result<Subset> {
    let text = std::fs::read_to_string(manifest)
        .with_context(|| format!("cannot read {}", manifest.display()))?;
    let mut table: toml::Table =
        toml::from_str(&text).with_context(|| format!("{} is not TOML", manifest.display()))?;
    let base = std::path::absolute(manifest.parent().unwrap_or(Path::new(".")))?;
    let out_dir = std::path::absolute(out.parent().unwrap_or(Path::new(".")))?;
    let relocate = |value: &mut toml::Value| {
        if base != out_dir
            && let Some(path) = value.as_str()
            && Path::new(path).is_relative()
        {
            *value = toml::Value::String(base.join(path).to_string_lossy().replace('\\', "/"));
        }
    };
    if let Some(defaults) = table
        .get_mut("defaults")
        .and_then(toml::Value::as_table_mut)
    {
        for key in ["captures", "evidence"] {
            if let Some(value) = defaults.get_mut(key) {
                relocate(value);
            }
        }
    }
    let by_hash: std::collections::BTreeMap<&str, &str> = affected
        .apps
        .iter()
        .filter_map(|a| Some((a.content_sha256.as_deref()?, a.app.as_str())))
        .collect();
    let mut result = Subset {
        path: out.to_string_lossy().into_owned(),
        ..Subset::default()
    };
    let mut kept = Vec::new();
    let workbooks = match table.remove("workbook") {
        Some(toml::Value::Array(items)) => items,
        _ => bail!("{} has no [[workbook]]", manifest.display()),
    };
    let catalog = rfm_run::affected::catalog(&Git::new(fleet), &affected.apps_at)?;
    let known: std::collections::BTreeSet<&str> = catalog
        .values()
        .filter_map(|(_, hash)| hash.as_deref())
        .collect();
    for mut item in workbooks {
        let Some(entry) = item.as_table_mut() else {
            continue;
        };
        let id = entry
            .get("id")
            .and_then(toml::Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let Some(file) = entry.get("workbook").and_then(toml::Value::as_str) else {
            bail!("workbook {id} names no file");
        };
        let path = base.join(file);
        let reader = std::fs::File::open(&path)
            .with_context(|| format!("cannot read {}", path.display()))?;
        let hash = rfm_tableau::content_sha256(
            std::io::BufReader::new(reader),
            &rfm_run::util::file_name(&path),
            &rfm_tableau::Limits::default(),
        )
        .with_context(|| format!("cannot compute the content digest of {}", path.display()))?;
        match by_hash.get(hash.as_str()) {
            Some(app) => {
                result.workbooks.push((id, (*app).to_owned()));
                for key in ["workbook", "capture", "evidence"] {
                    if let Some(value) = entry.get_mut(key) {
                        relocate(value);
                    }
                }
                kept.push(item);
            }
            None if known.contains(hash.as_str()) => {}
            None => result.unknown.push(id),
        }
    }
    let matched: std::collections::BTreeSet<&str> = result
        .workbooks
        .iter()
        .map(|(_, app)| app.as_str())
        .collect();
    result.missing = affected
        .apps
        .iter()
        .filter(|a| !matched.contains(a.app.as_str()))
        .map(|a| a.app.clone())
        .collect();
    if kept.is_empty() {
        bail!(
            "none of the manifest's workbooks is an affected app ({}): no manifest written",
            affected
                .apps
                .iter()
                .map(|a| a.app.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
    table.insert("workbook".to_owned(), toml::Value::Array(kept));
    let text = toml::to_string(&table)?;
    rfm_run::util::write(out, text)?;
    Ok(result)
}

fn parse_census(text: &str) -> Result<(String, PathBuf), String> {
    match text.split_once('=') {
        Some((tool, dir)) if !tool.is_empty() && !dir.is_empty() => {
            Ok((tool.to_owned(), PathBuf::from(dir)))
        }
        _ => Err(format!("expected <TOOL>=<CENSUS_RUNS>, not `{text}`")),
    }
}

fn truth(args: &TruthArgs) -> anyhow::Result<()> {
    let mut truth: serde_json::Value = rfm_run::util::read_json(&args.truth)?;
    if let (Some(root), Some(out)) = (&args.fill, &args.out) {
        let censuses = args.census.iter().cloned().collect();
        let filled = rfm_run::judged::fill(&mut truth, root, &censuses)?;
        rfm_run::util::write_json(out, &truth)?;
        eprintln!(
            "{} rows: {} kept, {} known, {} without their run, {} from their tool's census, \
             unknown by part {:?}",
            filled.rows,
            filled.kept,
            filled.known,
            filled.no_run,
            filled.from_census,
            filled.unknown
        );
        return crate::print_json(&filled);
    }
    let Some(census) = &args.stale else {
        bail!("give --fill <ROOT> --out <FILE> or --stale <CENSUS_RUNS>");
    };
    let report = rfm_run::judged::stale(&truth, census, &args.captures)?;
    eprintln!(
        "{} rows: {:?}; {} workbooks to rerun, {} current",
        report.rows,
        report.standing,
        report.rerun.len(),
        report.current
    );
    crate::print_json(&report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser as _;

    #[derive(Debug, clap::Parser)]
    struct Cli {
        #[command(flatten)]
        args: Args,
    }

    #[test]
    fn decide_takes_exactly_one_outcome() {
        let base = ["x", "decide", "f", "--kind", "calc", "--fingerprint", "ab"];
        assert!(Cli::try_parse_from(base).is_err());
        assert!(Cli::try_parse_from([&base[..], &["--defer", "5"]].concat()).is_ok());
        assert!(
            Cli::try_parse_from([&base[..], &["--defer", "5", "--reject", "no"]].concat()).is_err()
        );
        assert!(
            Cli::try_parse_from([
                "x",
                "decide",
                "f",
                "--kind",
                "shape",
                "--fingerprint",
                "ab",
                "--defer",
                "2"
            ])
            .is_err()
        );
    }
}
