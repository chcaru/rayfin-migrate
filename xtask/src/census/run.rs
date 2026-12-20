//! `cargo xtask census run`: every stage that needs no service, on every available workbook,
//! each stage in its own process with a time limit.
//!
//! Each workbook gets `runs/<id>/`: `outcome.json` (per stage: the outcome, the exit code, the
//! seconds and the cause), `rules.json` (the rules the program judges with, `gate rules`), and
//! the output of the stages the report reads (`extract.json`, `plan.json` with the offline plan
//! under `plan/`, `visual.json`, `assemble.json`), with each stage's standard error beside it
//! when not empty. The app is assembled on the offline plan
//! (`assemble --data-plan`), as `run` assembles it, unless `--no-data-plan`. A workbook with an
//! `outcome.json` is not run again unless `--force`.
//!
//! `--from <folder>` builds the list from a folder of workbooks ([`super::local`]). Without it,
//! supply `list.json` and `workbooks/` in the census directory. A list that names no workbook,
//! or names a file that is missing, is refused rather than run as an empty census.

use std::collections::{BTreeSet, VecDeque};
use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use anyhow::{Context as _, bail};
use serde::{Deserialize, Serialize};

use super::{EntryStatus, List, census_dir, read_json, write_json};

/// What `census run` is asked to do.
#[derive(Debug, clap::Args)]
pub struct RunArgs {
    /// The census directory. Default: `.rayfin-migrate/census` in the home directory.
    /// Without `--from`, supply `list.json` and `workbooks/` here.
    #[arg(long)]
    dir: Option<PathBuf>,
    /// The `rayfin-migrate` executable. Default: `release`, then `debug`, under
    /// $CARGO_TARGET_DIR or `target`.
    #[arg(long)]
    cli: Option<PathBuf>,
    /// The time limit of one stage, in seconds.
    #[arg(long, default_value_t = 180)]
    timeout: u64,
    /// Workbooks run at the same time.
    #[arg(long, default_value_t = 1)]
    jobs: usize,
    /// Run only this workbook; repeatable.
    #[arg(long = "id")]
    ids: Vec<String>,
    /// Run workbooks that already have an outcome again.
    #[arg(long)]
    force: bool,
    /// The clock reading plans are made under (`migrate plan --as-of`: an instant and a time
    /// zone), so that a worksheet reading the clock is not counted as blocked; the zone changes
    /// the dates a plan reads, never whether it plans.
    #[arg(long, default_value = rfm_pipeline::CENSUS_AS_OF)]
    as_of: String,
    /// Assemble without the offline plan, as censuses before the plan was passed did.
    #[arg(long)]
    no_data_plan: bool,
    /// Plan and assemble behind the maps switch (`--experimental-maps`), to count what the map
    /// component draws and omits; a census to compare with main's is run without it.
    #[arg(long)]
    experimental_maps: bool,
    /// Build the list from the `.twb` and `.twbx` files in this folder and its subfolders,
    /// read where they are with no network, writing `list.json` in the census
    /// directory; a workbook whose content changed since its last run is run again.
    #[arg(long)]
    from: Option<PathBuf>,
}

/// The stages, in pipeline order.
pub(super) const STAGES: &[&str] = &[
    "inspect", "extract", "resolve", "plan", "visual", "layout", "assemble",
];

/// How a stage ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum Outcome {
    /// Exit code 0.
    Ok,
    /// Assembly emitted the app with placeholders (exit code 1 and a scorecard).
    Incomplete,
    /// A reported error (a nonzero exit code after an `error:` message).
    Error,
    /// A panic, an abort or a stack overflow.
    Crash,
    /// Killed at the time limit.
    Timeout,
}

/// One stage's run.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct StageRun {
    pub stage: String,
    pub outcome: Outcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit: Option<i32>,
    pub seconds: f64,
    /// The panic location and message, the error message, or the exception; normalized so that
    /// equal causes on different workbooks compare equal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cause: Option<String>,
}

/// One workbook's runs (`outcome.json`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct WorkbookRun {
    pub id: String,
    pub stages: Vec<StageRun>,
}

/// Runs the command.
pub fn run(args: &RunArgs) -> anyhow::Result<()> {
    let dir = census_dir(args.dir.as_deref())?;
    let list_path = dir.join("list.json");
    let changed = match &args.from {
        Some(folder) => from_folder(folder, &list_path)?,
        None => BTreeSet::new(),
    };
    let list: List = read_json(&list_path)?;
    list.require_workbooks(&list_path)?;
    let cli = match &args.cli {
        Some(cli) => cli.clone(),
        None => default_cli()?,
    };
    eprintln!("running {}", cli.display());
    let rules = gate_rules(&cli);
    let mut queue = VecDeque::new();
    let mut missing = Vec::new();
    for entry in &list.entries {
        if entry.status != EntryStatus::Fetched
            || !(args.ids.is_empty() || args.ids.contains(&entry.id))
        {
            continue;
        }
        let Some(file) = &entry.file else { continue };
        let workbook = list.workbook(&dir, file);
        if !workbook.is_file() {
            missing.push(workbook.display().to_string());
            continue;
        }
        let out = dir.join("runs").join(&entry.id);
        if out.join("outcome.json").is_file() && !args.force && !changed.contains(&entry.id) {
            continue;
        }
        queue.push_back((entry.id.clone(), workbook, out));
    }
    if !missing.is_empty() {
        bail!(
            "{} listed workbook file(s) are missing: {}",
            missing.len(),
            missing.join(", ")
        );
    }
    let total = queue.len();
    eprintln!("{total} workbooks to run");
    let queue = Mutex::new(queue);
    let done = Mutex::new(0usize);
    let failures = Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for worker in 0..args.jobs.max(1) {
            let (queue, done, failures, cli, dir, rules) =
                (&queue, &done, &failures, &cli, &dir, rules.as_deref());
            scope.spawn(move || {
                let fleet = dir.join(format!("fleet-{worker}"));
                loop {
                    let next = queue.lock().ok().and_then(|mut q| q.pop_front());
                    let Some((id, workbook, out)) = next else {
                        break;
                    };
                    let result = run_workbook(cli, &workbook, &out, &fleet, args, &id, rules);
                    let n = done.lock().map(|mut d| {
                        *d += 1;
                        *d
                    });
                    match result {
                        Ok(summary) => eprintln!("[{}/{total}] {id}: {summary}", n.unwrap_or(0)),
                        Err(error) => {
                            eprintln!("[{}/{total}] {id}: {error:#}", n.unwrap_or(0));
                            if let Ok(mut f) = failures.lock() {
                                f.push(id);
                            }
                        }
                    }
                }
            });
        }
    });
    let failures = failures.into_inner().unwrap_or_default();
    if !failures.is_empty() {
        bail!(
            "{} workbook(s) could not be run (not a stage outcome: the census itself failed): {}",
            failures.len(),
            failures.join(", ")
        );
    }
    Ok(())
}

/// Builds `list.json` from a folder, and returns the ids whose content changed since the list it
/// replaces (to be run again). A supplied list is not replaced.
fn from_folder(folder: &Path, list_path: &Path) -> anyhow::Result<BTreeSet<String>> {
    let previous: Option<List> = if list_path.is_file() {
        Some(read_json(list_path)?)
    } else {
        None
    };
    if let Some(previous) = &previous
        && previous.folder.is_none()
        && !previous.entries.is_empty()
    {
        bail!(
            "{} holds a supplied list; use --from with a different --dir",
            list_path.display()
        );
    }
    let list = super::local::list(folder)?;
    let changed = previous
        .map(|previous| {
            list.entries
                .iter()
                .filter(|e| {
                    previous.entries.iter().any(|p| {
                        p.id == e.id
                            && (p.file != e.file
                                || p.file_sha256 != e.file_sha256
                                || p.content_sha256 != e.content_sha256)
                    })
                })
                .map(|e| e.id.clone())
                .collect()
        })
        .unwrap_or_default();
    eprintln!(
        "{} workbooks listed from {}",
        list.entries.len(),
        folder.display()
    );
    write_json(list_path, &list)?;
    Ok(changed)
}

fn default_cli() -> anyhow::Result<PathBuf> {
    let target = std::env::var_os("CARGO_TARGET_DIR").map_or_else(
        || rfm_testkit::workspace_root().join("target"),
        PathBuf::from,
    );
    let name = format!("rayfin-migrate{}", std::env::consts::EXE_SUFFIX);
    for profile in ["release", "debug"] {
        let path = target.join(profile).join(&name);
        if path.is_file() {
            return Ok(path);
        }
    }
    bail!(
        "no {name} under {}: build it (`cargo build -p rayfin-migrate --release`) or pass --cli",
        target.display()
    )
}

/// The rules the program judges with (`gate rules`), written beside each workbook's runs as
/// `rules.json` so that `fleet truth --stale` can tell a row judged by another version of a
/// gate. `None`, with a warning, for a program that cannot print them (one built before they
/// existed): its census leaves every row's rules unknown.
fn gate_rules(cli: &Path) -> Option<String> {
    let output = Command::new(cli).args(["gate", "rules"]).output();
    match output {
        Ok(o)
            if o.status.success()
                && serde_json::from_slice::<serde_json::Value>(&o.stdout)
                    .is_ok_and(|v| v["rules"].is_object()) =>
        {
            Some(String::from_utf8_lossy(&o.stdout).into_owned())
        }
        _ => {
            eprintln!(
                "warning: {} does not print its rules (`gate rules`): the census records none",
                cli.display()
            );
            None
        }
    }
}

fn run_workbook(
    cli: &Path,
    workbook: &Path,
    out: &Path,
    fleet: &Path,
    args: &RunArgs,
    id: &str,
    rules: Option<&str>,
) -> anyhow::Result<String> {
    if out.is_dir() {
        std::fs::remove_dir_all(out).with_context(|| format!("cannot clear {}", out.display()))?;
    }
    std::fs::create_dir_all(out).with_context(|| format!("cannot create {}", out.display()))?;
    if let Some(rules) = rules {
        let path = out.join("rules.json");
        std::fs::write(&path, rules).with_context(|| format!("cannot write {}", path.display()))?;
    }
    let path = workbook.to_string_lossy().into_owned();
    let plan_dir = out.join("plan").to_string_lossy().into_owned();
    let fleet_dir = fleet.to_string_lossy().into_owned();
    let mut stages = Vec::new();
    for stage in STAGES {
        // The app is assembled on the plan the plan stage wrote, as `run` assembles it: without
        // one its query modules are placeholders and its filter controls have no filter to set.
        let data_plan = (*stage == "assemble" && !args.no_data_plan)
            .then(|| planned(&out.join("plan")))
            .flatten()
            .map(|p| p.to_string_lossy().into_owned());
        let (arguments, keep): (Vec<&str>, bool) = match *stage {
            "inspect" => (vec!["inspect", &path], true),
            "extract" => (vec!["extract", &path], true),
            "resolve" => (vec!["resolve", &path], false),
            "plan" => {
                let mut arguments = vec![
                    "migrate",
                    "plan",
                    &path,
                    "--out",
                    &plan_dir,
                    "--as-of",
                    &args.as_of,
                ];
                if args.experimental_maps {
                    arguments.push("--experimental-maps");
                }
                (arguments, true)
            }
            "visual" => (vec!["visual", &path], true),
            "layout" => (vec!["layout", &path], false),
            _ => {
                let mut arguments = vec!["assemble", &path, "--out", &fleet_dir, "--no-gates"];
                if let Some(plan) = &data_plan {
                    arguments.extend(["--data-plan", plan]);
                }
                if args.experimental_maps {
                    arguments.push("--experimental-maps");
                }
                (arguments, true)
            }
        };
        let stdout = out.join(format!("{stage}.json"));
        let stderr = out.join(format!("{stage}.err"));
        let run = run_stage(
            cli,
            &arguments,
            &stdout,
            &stderr,
            Duration::from_secs(args.timeout),
            stage,
            &path,
        )?;
        if *stage == "assemble" {
            remove_app(fleet, &stdout);
        }
        if !keep || run.outcome == Outcome::Timeout {
            let _ = std::fs::remove_file(&stdout);
        }
        if std::fs::metadata(&stderr).is_ok_and(|m| m.len() == 0) {
            let _ = std::fs::remove_file(&stderr);
        }
        stages.push(run);
    }
    let summary: Vec<String> = stages
        .iter()
        .map(|s| format!("{} {:?}", s.stage, s.outcome))
        .collect();
    write_json(
        &out.join("outcome.json"),
        &WorkbookRun {
            id: id.to_owned(),
            stages,
        },
    )?;
    Ok(summary.join(", "))
}

/// The plan `migrate plan --out <dir>` wrote for the workbook (`<dir>/<package>/plan.json`), if any.
fn planned(dir: &Path) -> Option<std::path::PathBuf> {
    std::fs::read_dir(dir)
        .ok()?
        .filter_map(Result::ok)
        .map(|e| e.path().join("plan.json"))
        .find(|p| p.is_file())
}

/// Removes the generated app (the scorecard names its directory): only its outcome is counted.
fn remove_app(fleet: &Path, scorecard: &Path) {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Card {
        app_dir: String,
    }
    if let Ok(card) = read_json::<Card>(scorecard)
        && !card.app_dir.is_empty()
        && !card.app_dir.contains("..")
    {
        let _ = std::fs::remove_dir_all(fleet.join(card.app_dir));
    }
}

fn run_stage(
    cli: &Path,
    arguments: &[&str],
    stdout: &Path,
    stderr: &Path,
    limit: Duration,
    stage: &str,
    workbook: &str,
) -> anyhow::Result<StageRun> {
    let started = Instant::now();
    let mut child = Command::new(cli)
        .args(arguments)
        .stdin(Stdio::null())
        .stdout(
            File::create(stdout).with_context(|| format!("cannot create {}", stdout.display()))?,
        )
        .stderr(
            File::create(stderr).with_context(|| format!("cannot create {}", stderr.display()))?,
        )
        .env("RUST_BACKTRACE", "0")
        .spawn()
        .with_context(|| format!("cannot run {}", cli.display()))?;
    let status = loop {
        if let Some(status) = child.try_wait().context("cannot wait for a stage")? {
            break Some(status);
        }
        if started.elapsed() >= limit {
            let _ = child.kill();
            let _ = child.wait();
            break None;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let seconds = (started.elapsed().as_secs_f64() * 10.0).round() / 10.0;
    let err = std::fs::read(stderr).unwrap_or_default();
    let err = String::from_utf8_lossy(&err);
    let printed = std::fs::metadata(stdout).is_ok_and(|m| m.len() > 0);
    let (outcome, exit, cause) = classify(status, &err, printed, stage, workbook);
    Ok(StageRun {
        stage: stage.to_owned(),
        outcome,
        exit,
        seconds,
        cause,
    })
}

/// The outcome of a finished (`Some`) or killed (`None`) stage, from its exit status and
/// standard error.
pub(super) fn classify(
    status: Option<ExitStatus>,
    stderr: &str,
    printed: bool,
    stage: &str,
    workbook: &str,
) -> (Outcome, Option<i32>, Option<String>) {
    let Some(status) = status else {
        return (Outcome::Timeout, None, None);
    };
    let code = status.code();
    if status.success() {
        return (Outcome::Ok, code, None);
    }
    if let Some(panic) = panic_cause(stderr) {
        return (Outcome::Crash, code, Some(panic));
    }
    match code {
        Some(1) if stage == "assemble" && printed => (Outcome::Incomplete, code, None),
        Some(code) if code < 0 || code == 101 || code == 3 => {
            (Outcome::Crash, Some(code), Some(exception(code, stderr)))
        }
        None => (Outcome::Crash, None, Some("killed by a signal".to_owned())),
        Some(_) => (Outcome::Error, code, Some(error_cause(stderr, workbook))),
    }
}

/// `panicked at <file>:<line>:<col>: <message>` from a Rust panic report.
fn panic_cause(stderr: &str) -> Option<String> {
    let mut lines = stderr.lines();
    while let Some(line) = lines.next() {
        if let Some((_, at)) = line.split_once("panicked at ") {
            let at = at.trim_end_matches(':').replace('\\', "/");
            let message = lines.next().unwrap_or_default().trim();
            return Some(format!("panicked at {at}: {}", normalize(message)));
        }
    }
    None
}

fn exception(code: i32, stderr: &str) -> String {
    let unsigned = u32::from_ne_bytes(code.to_ne_bytes());
    let name = match unsigned {
        0xC000_00FD => "stack overflow",
        0xC000_0005 => "access violation",
        0xC000_0409 => "fail fast (abort)",
        3 => "abort",
        _ => "abnormal exit",
    };
    let detail = stderr
        .lines()
        .find(|l| l.contains("overflowed its stack") || l.contains("memory allocation"))
        .map(|l| format!(": {}", l.trim()))
        .unwrap_or_default();
    format!("{name} (0x{unsigned:08X}){detail}")
}

/// The last `error:` line (the CLI prints one), normalized.
fn error_cause(stderr: &str, workbook: &str) -> String {
    let line = stderr
        .lines()
        .rev()
        .find(|l| l.starts_with("error:") || l.starts_with("Error:"))
        .or_else(|| stderr.lines().rev().find(|l| !l.trim().is_empty()))
        .unwrap_or("no message");
    let line = line.replace(workbook, "<workbook>");
    let line = line.replace('\\', "/");
    normalize(
        line.trim_start_matches("error:")
            .trim_start_matches("Error:")
            .trim(),
    )
}

/// Replaces quoted text and numbers, so that the same cause on two workbooks compares equal.
pub(super) fn normalize(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' | '`' | '\u{2018}' | '\u{201C}' => {
                let close = match c {
                    '\u{2018}' => '\u{2019}',
                    '\u{201C}' => '\u{201D}',
                    other => other,
                };
                for d in chars.by_ref() {
                    if d == close {
                        break;
                    }
                }
                out.push(c);
                out.push('…');
                out.push(close);
            }
            d if d.is_ascii_digit() => {
                while chars.peek().is_some_and(char::is_ascii_digit) {
                    chars.next();
                }
                out.push('N');
            }
            other => out.push(other),
        }
    }
    if out.chars().count() > 200 {
        out = out.chars().take(200).collect();
        out.push('…');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{error_cause, normalize, panic_cause};

    #[test]
    fn causes_are_normalized_so_equal_causes_compare_equal() {
        assert_eq!(
            normalize("cannot parse \"Sheet 12\" at line 34"),
            "cannot parse \"…\" at line N"
        );
        let stderr = "thread 'main' panicked at crates\\calc\\src\\parser.rs:120:9:\n\
                      index out of bounds: the len is 3 but the index is 7\nnote: run with …";
        assert_eq!(
            panic_cause(stderr).as_deref(),
            Some(
                "panicked at crates/calc/src/parser.rs:120:9: index out of bounds: the len is N \
                 but the index is N"
            )
        );
        assert_eq!(
            error_cause(
                "warning: x\nerror: cannot read C:\\w\\a.twbx: bad zip\n",
                "C:\\w\\a.twbx"
            ),
            "cannot read <workbook>: bad zip"
        );
    }
}
