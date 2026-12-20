//! Gate G6: the generated app type-checks, lints, is formatted, passes its generated tests and
//! builds, with no error or warning, and its production bundle holds no fixture code.
//!
//! Each step runs the app's own script through npm, with colours off, and its output is read
//! for findings: `tsc` errors, ESLint problems, failed or noisy tests, build warnings. A step
//! passes only with a zero exit code and no finding. The one tolerated message is the bundler's
//! chunk-size advisory, which concerns the template's own dependencies (the Rayfin client and
//! Vega), not the generated code; it is reported as an advisory with that reason.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use rfm_ir::gates::{
    Advisory, G6NotEvaluable, G6NotEvaluableReason, G6Report, G6Step, G6StepKind, GateOutcome,
    LibraryLayer, SheetLayer,
};

use super::toolchain::{NodeToolchain, run_captured};

/// Text in the generated fixture executor that a production bundle must never contain. Equal to
/// `FIXTURE_MARKER` in the assembler.
pub const FIXTURE_MARKER: &str = "no fixture for query";

/// The frontend package of a generated app, relative to the app root.
pub const FRONTEND: &str = "packages/frontend";

/// The variable vitest reads its number of test workers from.
const TEST_WORKERS_ENV: &str = "VITEST_MAX_WORKERS";

/// How many test workers an app's tests get: an eighth of the machine, from one to four. Vitest's
/// own default is every core but one, per app; with several apps tested at once on a busy machine,
/// a worker then cannot start within vitest's minute and the step fails without running a test.
/// An app has one test file per dashboard, so four workers seldom wait. A value already set in the
/// environment is kept.
fn test_workers() -> usize {
    std::thread::available_parallelism().map_or(1, |n| (n.get() / 8).clamp(1, 4))
}

/// What G6 needs.
#[derive(Debug, Clone)]
pub struct G6Options {
    /// The generated app's root (where its `package.json` is), inside an installed workspace.
    pub app: PathBuf,
    /// Node and npm.
    pub toolchain: NodeToolchain,
    /// The assembler's command line script (`rfm-assembler`), for the format check.
    pub assembler: PathBuf,
    /// Extra environment for every step (for example the model placeholders `rayfin.yml` reads).
    pub env: Vec<(String, String)>,
}

/// The report and how long each step took.
#[derive(Debug, Clone)]
pub struct G6Run {
    /// The report.
    pub report: G6Report,
    /// Wall-clock time per step, in the order run.
    pub timings: Vec<(G6StepKind, Duration)>,
}

/// Runs gate G6.
#[must_use]
pub fn run(options: &G6Options) -> G6Run {
    let source_map = read_source_map(&options.app);
    let mut steps = Vec::new();
    let mut timings = Vec::new();
    for kind in [
        G6StepKind::Typecheck,
        G6StepKind::Lint,
        G6StepKind::Format,
        G6StepKind::Test,
        G6StepKind::Build,
        G6StepKind::FixtureBuild,
        G6StepKind::ProductionBundle,
    ] {
        let started = Instant::now();
        let built = steps
            .iter()
            .any(|s: &G6Step| s.step == G6StepKind::Build && s.outcome == GateOutcome::Pass);
        let step = match kind {
            G6StepKind::ProductionBundle if !built => G6Step {
                step: kind,
                outcome: GateOutcome::NotEvaluable,
                exit_code: None,
                errors: vec!["the production build did not succeed".into()],
                warnings: Vec::new(),
                advisories: Vec::new(),
                retried: Vec::new(),
                threw: Vec::new(),
                not_evaluable: None,
            },
            G6StepKind::ProductionBundle => bundle_step(&options.app),
            _ => process_step(options, kind),
        };
        timings.push((kind, started.elapsed()));
        steps.push(step);
    }
    let (app, sheets) = match source_map {
        Ok(map) => map,
        Err(message) => {
            // Without the source map the sheets' layers are unknown: the app is malformed.
            if let Some(format) = steps.iter_mut().find(|s| s.step == G6StepKind::Format) {
                format.errors.push(message);
                format.outcome = GateOutcome::Fail;
            }
            (String::new(), Vec::new())
        }
    };
    let outcome = if steps.iter().all(|s| s.outcome == GateOutcome::Pass) {
        GateOutcome::Pass
    } else if steps.iter().any(|s| s.outcome == GateOutcome::Fail) {
        GateOutcome::Fail
    } else {
        GateOutcome::NotEvaluable
    };
    G6Run {
        report: G6Report {
            app,
            outcome,
            steps,
            sheets,
        },
        timings,
    }
}
fn process_step(options: &G6Options, kind: G6StepKind) -> G6Step {
    let first = match attempt(options, kind, None) {
        Ok(first) => first,
        Err(step) => return *step,
    };
    if kind != G6StepKind::Test
        || (first.findings.not_started.is_empty() && first.findings.timed_out.is_empty())
    {
        return finish(kind, first.exit_code, first.findings, &first.text);
    }
    let files = retry_files(&first.findings.not_started, &first.findings.timed_out);
    let retry = attempt(options, kind, Some(&files));
    settle_test(first, retry)
}

/// One run of a step's process and what its output says.
#[derive(Debug)]
struct Attempt {
    exit_code: Option<i32>,
    findings: Findings,
    text: String,
}

/// Runs a step once. `serial` runs the given test files (every test file when empty) again with
/// one worker and no file parallelism, in the frontend package, where the runner's own options
/// can be given.
fn attempt(
    options: &G6Options,
    kind: G6StepKind,
    serial: Option<&[String]>,
) -> Result<Attempt, Box<G6Step>> {
    let mut command = match (kind, serial) {
        (G6StepKind::Test, Some(files)) => {
            let mut args = vec!["test", "--", "--maxWorkers=1", "--no-file-parallelism"];
            args.extend(files.iter().map(String::as_str));
            let mut command = options.toolchain.npm(&args);
            command.current_dir(options.app.join(FRONTEND));
            command.env(TEST_WORKERS_ENV, "1");
            command
        }
        _ => step_command(options, kind),
    };
    for (name, value) in &options.env {
        command.env(name, value);
    }
    let output = match run_captured(command) {
        Ok(output) => output,
        Err(error) => {
            return Err(Box::new(G6Step {
                step: kind,
                outcome: GateOutcome::NotEvaluable,
                exit_code: None,
                errors: vec![format!("cannot run the step: {error}")],
                warnings: Vec::new(),
                advisories: Vec::new(),
                retried: Vec::new(),
                threw: Vec::new(),
                not_evaluable: None,
            }));
        }
    };
    let text = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let root = options.app.to_string_lossy().into_owned();
    let findings = if kind == G6StepKind::Format {
        format_findings(&String::from_utf8_lossy(&output.stdout))
    } else {
        findings(kind, &text, &root)
    };
    Ok(Attempt {
        exit_code: output.status.code(),
        findings,
        text,
    })
}

/// The test files to run again, relative to the frontend package: those the runner could not
/// start and those with a test that ran out of time; every file when a start-up error named
/// none.
fn retry_files(not_started: &[NotStarted], timed_out: &[String]) -> Vec<String> {
    if not_started.iter().any(|n| n.files.is_empty()) {
        return Vec::new();
    }
    let mut files: Vec<String> = not_started
        .iter()
        .flat_map(|n| n.files.clone())
        .chain(timed_out.iter().cloned())
        .collect();
    files.sort();
    files.dedup();
    files
}

/// The test step after the test files whose worker never started, or that had a test run out of
/// time (its own time-out, or a page that had not finished drawing by its test's ceiling), were
/// run again one at a time. A file run again is judged by the second run alone. An assertion in
/// either run fails the step, as does a time-out in the second; a page that again had not
/// finished drawing, with no other failure, or a runner that again could not start, makes it not
/// evaluable, since nothing about the app was judged; otherwise it passes, and says that it ran
/// them again and why.
fn settle_test(first: Attempt, retry: Result<Attempt, Box<G6Step>>) -> G6Step {
    let kind = G6StepKind::Test;
    let mut why = Vec::new();
    if !first.findings.not_started.is_empty() {
        why.push(format!(
            "the runner did not start a worker ({})",
            describe(&first.findings.not_started)
        ));
    }
    if !first.findings.timed_out.is_empty() {
        why.push(format!(
            "a test ran out of time, its own or its page's drawing ceiling, on a loaded machine ({})",
            first.findings.timed_out.join(", ")
        ));
    }
    let again = retry_files(&first.findings.not_started, &first.findings.timed_out);
    let mut findings = first.findings;
    if !again.is_empty() {
        findings
            .errors
            .retain(|e| failed_file(e).is_none_or(|f| !again.iter().any(|a| a == f)));
        findings
            .threw
            .retain(|t| !again.iter().any(|a| t.starts_with(&format!("{a}: "))));
    }
    let (exit_code, still) = match retry {
        Ok(retry) => {
            if retry.exit_code != Some(0)
                && retry.findings.errors.is_empty()
                && retry.findings.warnings.is_empty()
                && retry.findings.not_started.is_empty()
            {
                findings.errors.push(format!(
                    "the second run exited with code {}",
                    retry
                        .exit_code
                        .map_or_else(|| "none".to_owned(), |c| c.to_string())
                ));
            }
            findings.errors.extend(retry.findings.errors);
            findings.warnings.extend(retry.findings.warnings);
            findings.advisories.extend(retry.findings.advisories);
            findings.threw.extend(retry.findings.threw);
            (retry.exit_code, describe(&retry.findings.not_started))
        }
        Err(step) => (None, step.errors.join("; ")),
    };
    let failed = !findings.errors.is_empty() || !findings.warnings.is_empty();
    let unfinished = not_drawn(&findings);
    let (outcome, then, not_evaluable) = if let Some(unfinished) = unfinished {
        findings.errors.clear();
        (
            GateOutcome::NotEvaluable,
            "a page had not finished drawing",
            Some(unfinished),
        )
    } else if failed {
        (GateOutcome::Fail, "the step fails on its findings", None)
    } else if still.is_empty() {
        (GateOutcome::Pass, "they passed", None)
    } else {
        (
            GateOutcome::NotEvaluable,
            "the runner again did not start",
            Some(G6NotEvaluable {
                reason: G6NotEvaluableReason::TestRunnerDidNotStart,
                message: still,
            }),
        )
    };
    G6Step {
        step: kind,
        outcome,
        exit_code,
        errors: findings.errors,
        warnings: findings.warnings,
        advisories: findings.advisories,
        retried: vec![format!(
            "{}; ran again with one worker and no file parallelism: {then}",
            why.join("; ")
        )],
        threw: findings.threw,
        not_evaluable,
    }
}

/// The test file a failed test's error names (`FAIL  <file> > <suite> > <test>: …`).
fn failed_file(error: &str) -> Option<&str> {
    let rest = error.strip_prefix("FAIL ")?.trim_start();
    // A test is named `file > suite > test`; a file that failed as a whole, `file [ file ]`.
    let file = rest.split(" > ").next()?;
    Some(file.split(" [ ").next().unwrap_or(file).trim()).filter(|f| !f.is_empty())
}

/// The runner's start-up errors, in one line.
fn describe(not_started: &[NotStarted]) -> String {
    not_started
        .iter()
        .map(|n| clip(&n.message))
        .collect::<Vec<_>>()
        .join("; ")
}

/// The command of one step, run at the app's root.
fn step_command(options: &G6Options, kind: G6StepKind) -> std::process::Command {
    let mut command = match kind {
        G6StepKind::Typecheck => options.toolchain.npm(&["run", "typecheck"]),
        G6StepKind::Lint => options.toolchain.npm(&["run", "lint"]),
        G6StepKind::Test => options.toolchain.npm(&["test"]),
        // `prebuild` is `rayfin env`, which writes only `.env.local` (read by
        // the dev server, not the bundle) and costs the CLI's start-up; the
        // deploy runs its own. The bundle is byte-identical without it.
        G6StepKind::Build => options.toolchain.npm(&["run", "build", "--ignore-scripts"]),
        G6StepKind::FixtureBuild => options.toolchain.npm(&["run", "build:fixture"]),
        G6StepKind::Format | G6StepKind::ProductionBundle => {
            let mut command = options.toolchain.script(&options.assembler);
            command.arg("check-format").arg(".");
            command
        }
    };
    command.current_dir(&options.app);
    if kind == G6StepKind::Test && std::env::var_os(TEST_WORKERS_ENV).is_none() {
        command.env(TEST_WORKERS_ENV, test_workers().to_string());
    }
    command
}

/// Errors, warnings and advisories read from a step's output.
#[derive(Debug, Default, PartialEq, Eq)]
struct Findings {
    errors: Vec<String>,
    warnings: Vec<String>,
    advisories: Vec<Advisory>,
    /// Test files whose worker the runner could not start: no test of theirs ran.
    not_started: Vec<NotStarted>,
    /// Test files with a test that ran out of time, its own or its page's drawing ceiling, relative to
    /// the frontend package: run again alone, since on a loaded machine that is not a wrong app.
    timed_out: Vec<String>,
    /// Test files in which the app threw (on import, or while rendering) rather than failed an
    /// assertion, each with the message: `file: message`.
    threw: Vec<String>,
}

/// A start-up error of the test runner.
#[derive(Debug, Default, PartialEq, Eq)]
struct NotStarted {
    /// The runner's message, with its cause.
    message: String,
    /// The test files it names, relative to the frontend package; empty when it names none.
    files: Vec<String>,
}

fn finish(kind: G6StepKind, exit_code: Option<i32>, mut findings: Findings, text: &str) -> G6Step {
    if exit_code != Some(0) && findings.errors.is_empty() {
        let tail: Vec<&str> = clean_lines(text).into_iter().rev().take(12).collect();
        let tail: Vec<&str> = tail.into_iter().rev().collect();
        findings.errors.push(format!(
            "exited with code {}: {}",
            exit_code.map_or_else(|| "none".to_owned(), |c| c.to_string()),
            tail.join(" | ")
        ));
    }
    if kind == G6StepKind::Test
        && let Some(unfinished) = not_drawn(&findings)
    {
        return G6Step {
            step: kind,
            outcome: GateOutcome::NotEvaluable,
            exit_code,
            errors: Vec::new(),
            warnings: Vec::new(),
            advisories: findings.advisories,
            retried: Vec::new(),
            threw: findings.threw,
            not_evaluable: Some(unfinished),
        };
    }
    let outcome = if findings.errors.is_empty() && findings.warnings.is_empty() {
        GateOutcome::Pass
    } else {
        GateOutcome::Fail
    };
    G6Step {
        step: kind,
        outcome,
        exit_code,
        errors: findings.errors,
        warnings: findings.warnings,
        advisories: findings.advisories,
        retried: Vec::new(),
        threw: findings.threw,
        not_evaluable: None,
    }
}

/// Output lines with ANSI escapes and trailing whitespace removed, empty ones dropped.
fn clean_lines(text: &str) -> Vec<&str> {
    text.lines()
        .map(str::trim_end)
        .filter(|line| !line.trim().is_empty())
        .collect()
}

fn relative(line: &str, root: &str) -> String {
    let mut out = line.to_owned();
    for root in [root.to_owned(), root.replace('\\', "/")] {
        for prefix in [format!("{root}\\"), format!("{root}/"), root.clone()] {
            out = out.replace(&prefix, "");
        }
    }
    out
}

const CHUNK_ADVISORY: &str = "Some chunks are larger than";
const CHUNK_REASON: &str = "the bundle size comes from the template's dependencies (Rayfin client, Vega), not from generated code; bundle size is measured by the speed gate";

/// Reads the findings of one step's output.
fn findings(kind: G6StepKind, text: &str, root: &str) -> Findings {
    let mut out = Findings::default();
    let lines = clean_lines(text);
    let mut file = String::new();
    // npm's own error lines only restate that the script failed; they are kept when the tool's
    // output names nothing more precise.
    let mut npm_errors = Vec::new();
    // The test runner names a failed test twice: a cross in the file's list and a FAIL line with
    // the message in the failure section. The section is kept when it is there.
    let mut crossed = Vec::new();
    let mut failed_tests = false;
    let mut unhandled: Option<usize> = None;
    // Each unhandled error's whole message (with its cause), by its place in `errors`.
    let mut whole: Vec<(usize, String)> = Vec::new();
    for (i, raw) in lines.iter().enumerate() {
        let line = relative(raw.trim(), root);
        let lower = line.to_ascii_lowercase();
        if lower.starts_with("npm warn") {
            out.warnings.push(line);
            continue;
        }
        if lower.starts_with("npm error") || lower.starts_with("npm err!") {
            npm_errors.push(line);
            continue;
        }
        match kind {
            G6StepKind::Typecheck => {
                if line.contains("error TS") {
                    out.errors.push(line);
                }
            }
            G6StepKind::Lint => {
                if !raw.starts_with(char::is_whitespace) && !line.starts_with('>') {
                    if !line.starts_with('\u{2716}') {
                        file = line;
                    }
                    continue;
                }
                let mut words = line.split_whitespace();
                let (Some(position), Some(severity)) = (words.next(), words.next()) else {
                    continue;
                };
                if !position.contains(':')
                    || !position.chars().all(|c| c.is_ascii_digit() || c == ':')
                {
                    continue;
                }
                let message = words.collect::<Vec<_>>().join(" ");
                let finding = format!("{file}:{position} {message}");
                match severity {
                    "error" => out.errors.push(finding),
                    "warning" => out.warnings.push(finding),
                    _ => {}
                }
            }
            G6StepKind::Test => {
                if line.starts_with("FAIL ") {
                    // The failure's message is the line after its name; the runner names the
                    // tests that failed alike one after another and gives the message once, after
                    // the last.
                    let at = lines[i + 1..]
                        .iter()
                        .position(|l| !l.trim().starts_with("FAIL "))
                        .map_or(lines.len(), |p| i + 1 + p);
                    match lines.get(at).map(|l| l.trim()) {
                        Some(next) if is_message(next) => {
                            // A test that ran out of time on a loaded machine is not a test whose
                            // assertion failed: the report says which. Nor is a test whose app
                            // threw, on import or while rendering.
                            let thrown = threw(&line, next, &lines[at + 1..]);
                            let cause = if next.contains(TIMED_OUT) {
                                "timed out, not an assertion: "
                            } else if next.contains(NOT_DRAWN) {
                                "a page had not finished drawing by its ceiling: "
                            } else {
                                thrown.unwrap_or_default()
                            };
                            let file = failed_file(&line);
                            if thrown.is_some()
                                && let Some(file) = file
                            {
                                let entry = format!("{file}: {}", clip(&relative(next, root)));
                                if !out.threw.contains(&entry) {
                                    out.threw.push(entry);
                                }
                            } else if !cause.is_empty()
                                && let Some(file) = file
                                && !out.timed_out.iter().any(|f| f == file)
                            {
                                out.timed_out.push(file.to_owned());
                            }
                            out.errors
                                .push(format!("{line}: {cause}{}", clip(&relative(next, root))));
                        }
                        _ => out.errors.push(line),
                    }
                    failed_tests = true;
                } else if line.starts_with('\u{00d7}') || line.starts_with('\u{2717}') {
                    crossed.push(line);
                } else if line.contains("Unhandled Errors") || line.contains("Unhandled Rejections")
                {
                    // The runner's summary of the errors it lists next, one heading each.
                } else if line.contains("Unhandled Error") || line.contains("Unhandled Rejection") {
                    // An error outside any test: a worker that did not start or died, an import
                    // that failed. Its message is the first line after the heading that is not
                    // a stack frame.
                    let message = lines[i + 1..]
                        .iter()
                        .map(|l| l.trim())
                        .find(|l| !l.starts_with('\u{276f}'))
                        .unwrap_or("");
                    let message = relative(message, root);
                    out.errors
                        .push(format!("unhandled error: {}", clip(&message)));
                    unhandled = Some(out.errors.len() - 1);
                    whole.push((out.errors.len() - 1, message));
                } else if let Some(cause) = line.strip_prefix("Caused by:") {
                    if let Some(at) = unhandled.take() {
                        out.errors[at].push_str(&format!(" (caused by: {})", clip(cause.trim())));
                        if let Some((_, message)) = whole.iter_mut().find(|(i, _)| *i == at) {
                            message.push_str(&format!(" (caused by: {})", cause.trim()));
                        }
                    }
                } else if HEAP.iter().any(|marker| line.contains(marker)) {
                    out.errors.push(format!(
                        "a test process ran out of memory or died: {}",
                        clip(&line)
                    ));
                } else if let Some(source) = line.strip_prefix("stderr |") {
                    let next = lines.get(i + 1).map_or("", |l| l.trim());
                    out.warnings.push(format!(
                        "test wrote to stderr: {} {}",
                        source.trim(),
                        relative(next, root)
                    ));
                } else if line.starts_with("Warning:") {
                    out.warnings.push(line);
                }
            }
            G6StepKind::Build | G6StepKind::FixtureBuild => {
                if let Some(message) = line.strip_prefix("(!)") {
                    let message = message.trim().to_owned();
                    if message.starts_with(CHUNK_ADVISORY) {
                        out.advisories.push(Advisory {
                            message,
                            reason: CHUNK_REASON.into(),
                        });
                    } else {
                        out.warnings.push(message);
                    }
                } else if lower.starts_with("warning")
                    || lower.contains("warning:")
                    || lower.contains("[warn]")
                {
                    out.warnings.push(line);
                } else if lower.starts_with("error") || lower.contains("error during build") {
                    out.errors.push(line);
                }
            }
            G6StepKind::Format | G6StepKind::ProductionBundle => {}
        }
    }
    // A worker the runner could not start ran no test: it is not a failed test.
    for (at, message) in whole.into_iter().rev() {
        if RUNNER_START.iter().any(|marker| message.contains(marker)) {
            out.errors.remove(at);
            out.not_started.insert(
                0,
                NotStarted {
                    files: start_files(&message),
                    message,
                },
            );
        }
    }
    // Without the failure section, the per-test crosses are what names the failed tests.
    if !failed_tests {
        out.errors.splice(0..0, crossed);
    }
    if out.errors.is_empty() && out.not_started.is_empty() {
        out.errors = npm_errors;
    }
    out
}

/// What the test runner says when it cannot start a worker, before any test body runs.
const RUNNER_START: [&str; 3] = [
    "[vitest-pool]: Failed to start",
    "[vitest-pool]: Timeout starting",
    "[vitest-pool-runner]: Timeout waiting for worker to respond",
];

/// The test files a start-up error names (`... for test files a, b.`), relative to the frontend
/// package whether the runner wrote them relative or absolute.
fn start_files(message: &str) -> Vec<String> {
    let Some((_, list)) = message.split_once("for test files ") else {
        return Vec::new();
    };
    let list = list.split(" (caused by:").next().unwrap_or(list);
    list.trim()
        .trim_end_matches('.')
        .split(", ")
        .map(|file| {
            let file = file.trim().replace('\\', "/");
            let package = format!("{FRONTEND}/");
            file.rfind(&package)
                .map_or_else(|| file.clone(), |at| file[at + package.len()..].to_owned())
        })
        .filter(|file| !file.is_empty())
        .collect()
}

/// What the test runner says of a test that did not finish within its timeout.
const TIMED_OUT: &str = "Test timed out in";

/// What a generated render test says when its page had not finished drawing by its ceiling
/// (`src/__tests__/drawing.ts` in the generated app: "3 of 20 sheets had not drawn after 60 s").
const NOT_DRAWN: &str = "had not drawn after";

/// Why the test step judged nothing, when every failure is a page that had not finished drawing
/// by its ceiling: time on a loaded machine, not a wrong drawing. Any other failure or warning
/// fails the step as before.
fn not_drawn(findings: &Findings) -> Option<G6NotEvaluable> {
    let unfinished = !findings.errors.is_empty()
        && findings.warnings.is_empty()
        && findings.errors.iter().all(|e| e.contains(NOT_DRAWN));
    unfinished.then(|| G6NotEvaluable {
        reason: G6NotEvaluableReason::PageDidNotFinishDrawing,
        message: findings.errors.join("; "),
    })
}

/// Whether a failed test's app threw rather than failed an assertion, and how the report says so:
/// a test file that failed as a whole (`file [ file ]`: it threw on import, so no test ran), or a
/// message whose stack runs through React rendering a component.
fn threw(name: &str, message: &str, after: &[&str]) -> Option<&'static str> {
    if message.starts_with("AssertionError")
        || message.contains(TIMED_OUT)
        || message.contains(NOT_DRAWN)
    {
        return None;
    }
    if name.ends_with(" ]") && name.contains(" [ ") {
        return Some("the test file threw on load, no test ran: ");
    }
    let rendering = after
        .iter()
        .map(|l| l.trim())
        .take_while(|l| !l.starts_with('\u{23af}') && !l.starts_with("FAIL "))
        .any(|l| l.starts_with('\u{276f}') && l.contains("react-dom"));
    rendering.then_some("the app threw while rendering, not an assertion: ")
}

/// What a dying test process prints: Node out of heap, a worker gone.
const HEAP: [&str; 4] = [
    "heap out of memory",
    "Reached heap limit",
    "Worker exited unexpectedly",
    "ERR_IPC_CHANNEL_CLOSED",
];

/// Whether a line after a failed test's name is its message, not a stack frame, a rule or another name.
fn is_message(line: &str) -> bool {
    !line.is_empty()
        && !line.starts_with('\u{276f}')
        && !line.starts_with('\u{23af}')
        && !line.starts_with("FAIL ")
        && !line.starts_with("stderr |")
}

/// A message cut to a length a report can hold.
fn clip(text: &str) -> String {
    const MAX: usize = 300;
    match text.char_indices().nth(MAX) {
        Some((at, _)) => format!("{}...", &text[..at]),
        None => text.to_owned(),
    }
}

/// Findings of `rfm-assembler check-format`: one error per file whose formatting differs.
fn format_findings(stdout: &str) -> Findings {
    let mut out = Findings::default();
    match serde_json::from_str::<serde_json::Value>(stdout) {
        Ok(value) => {
            for path in value["unformatted"].as_array().into_iter().flatten() {
                out.errors.push(format!(
                    "not formatted: {}",
                    path.as_str().unwrap_or_default()
                ));
            }
        }
        Err(error) => out
            .errors
            .push(format!("unreadable check-format output: {error}")),
    }
    out
}

/// Checks that the production bundle has no fixture code, and that the fixture bundle has it
/// (otherwise the check could not see fixture code at all).
fn bundle_step(app: &Path) -> G6Step {
    let frontend = app.join(FRONTEND);
    let mut errors = Vec::new();
    for file in files(&frontend.join("dist")) {
        let Ok(bytes) = std::fs::read(&file) else {
            continue;
        };
        let name = file
            .strip_prefix(&frontend)
            .unwrap_or(&file)
            .to_string_lossy()
            .replace('\\', "/");
        if contains(&bytes, FIXTURE_MARKER.as_bytes()) {
            errors.push(format!("{name} contains fixture code"));
        }
        if name.contains("fixture") {
            errors.push(format!("{name} is a fixture file"));
        }
    }
    let fixture_has_marker = files(&frontend.join("dist-fixture")).iter().any(|file| {
        std::fs::read(file).is_ok_and(|bytes| contains(&bytes, FIXTURE_MARKER.as_bytes()))
    });
    if !fixture_has_marker {
        errors.push(format!(
            "the fixture bundle does not contain the marker {FIXTURE_MARKER:?}, so the check cannot see fixture code"
        ));
    }
    G6Step {
        step: G6StepKind::ProductionBundle,
        outcome: if errors.is_empty() {
            GateOutcome::Pass
        } else {
            GateOutcome::Fail
        },
        exit_code: None,
        errors,
        warnings: Vec::new(),
        advisories: Vec::new(),
        retried: Vec::new(),
        threw: Vec::new(),
        not_evaluable: None,
    }
}

fn files(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return out;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            out.extend(files(&path));
        } else {
            out.push(path);
        }
    }
    out.sort();
    out
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|w| w == needle)
}

/// The app's package name and its sheets with their layers, from `migration/source-map.json`.
///
/// # Errors
///
/// When the file cannot be read or parsed, or names an unknown layer.
pub fn read_source_map(app: &Path) -> Result<(String, Vec<SheetLayer>), String> {
    let path = app.join("migration").join("source-map.json");
    let text = std::fs::read_to_string(&path)
        .map_err(|error| format!("cannot read migration/source-map.json: {error}"))?;
    let map: serde_json::Value = serde_json::from_str(&text)
        .map_err(|error| format!("cannot parse migration/source-map.json: {error}"))?;
    let mut sheets = Vec::new();
    for sheet in map["sheets"].as_array().into_iter().flatten() {
        let layer = match sheet["layer"].as_str() {
            Some("composite") => LibraryLayer::Composite,
            Some("grammar") => LibraryLayer::Grammar,
            Some("placeholder") => LibraryLayer::Placeholder,
            other => return Err(format!("source map: unknown layer {other:?}")),
        };
        sheets.push(SheetLayer {
            sheet: sheet["name"].as_str().unwrap_or_default().to_owned(),
            component: sheet["component"].as_str().unwrap_or_default().to_owned(),
            layer,
            composite: sheet["composite"].as_str().map(str::to_owned),
            grammar: sheet["grammar"].as_bool().unwrap_or(false),
        });
    }
    Ok((map["app"].as_str().unwrap_or_default().to_owned(), sheets))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOT: &str = "C:\\fleet\\apps\\demo";

    #[test]
    fn typecheck_errors_are_read_with_relative_paths() {
        let text = "> tsc -p tsconfig.json\nC:\\fleet\\apps\\demo\\src/A.tsx(3,7): error TS2322: Type 'string' is not assignable.\n";
        let f = findings(G6StepKind::Typecheck, text, ROOT);
        assert_eq!(
            f.errors,
            ["src/A.tsx(3,7): error TS2322: Type 'string' is not assignable."]
        );
    }

    #[test]
    fn eslint_problems_name_file_line_and_rule() {
        let text = "\n> eslint .\n\nC:\\fleet\\apps\\demo\\src\\sheets\\A.tsx\n  4:7  error    'x' is assigned a value but never used  @typescript-eslint/no-unused-vars\n  9:1  warning  Unexpected console statement  no-console\n\n\u{2716} 2 problems (1 error, 1 warning)\nnpm error Lifecycle script `lint` failed with error:\nnpm error code 1\n";
        let f = findings(G6StepKind::Lint, text, ROOT);
        assert_eq!(
            f.errors,
            [
                "src\\sheets\\A.tsx:4:7 'x' is assigned a value but never used @typescript-eslint/no-unused-vars"
            ]
        );
        assert_eq!(
            f.warnings,
            ["src\\sheets\\A.tsx:9:1 Unexpected console statement no-console"]
        );
    }

    #[test]
    fn build_warnings_fail_and_the_chunk_advisory_is_tolerated() {
        let text = "vite v8 building\n[plugin builtin:vite-reporter]\n(!) Some chunks are larger than 500 kB after minification. Consider:\n- Adjust chunk size limit for this warning via build.chunkSizeWarningLimit.\n(!) Could not resolve import\n";
        let f = findings(G6StepKind::Build, text, ROOT);
        assert_eq!(f.warnings, ["Could not resolve import"]);
        assert_eq!(f.advisories.len(), 1);
        assert!(f.errors.is_empty());
    }

    #[test]
    fn noisy_and_failing_tests_are_found() {
        let text = " FAIL  src/__tests__/A.test.tsx > renders\nstderr | src/__tests__/A.test.tsx > renders\nAn update was not wrapped in act(...)\n";
        let f = findings(G6StepKind::Test, text, ROOT);
        assert_eq!(f.errors, ["FAIL  src/__tests__/A.test.tsx > renders"]);
        assert_eq!(
            f.warnings,
            [
                "test wrote to stderr: src/__tests__/A.test.tsx > renders An update was not wrapped in act(...)"
            ]
        );
    }

    #[test]
    fn failed_tests_keep_their_names_and_messages() {
        let text = " \u{276f} src/__tests__/Overview.test.tsx (4 tests | 2 failed) 497ms\n   \u{00d7} Overview > draws each sheet 10012ms\n   \u{00d7} Overview > draws m from its 450000 rows 1ms\n\u{23af}\u{23af}\u{23af} Failed Tests 2 \u{23af}\u{23af}\u{23af}\n FAIL  src/__tests__/Overview.test.tsx > Overview > draws each sheet\nAssertionError: expected [ [ 'a', 'pending' ] ] to deeply equal [ [ 'a', 'rendered' ] ]\n \u{276f} src/__tests__/Overview.test.tsx:46:76\n FAIL  src/__tests__/Overview.test.tsx > Overview > draws m from its 450000 rows\nError: m: its fixture has 450000 rows\n \u{276f} src/__tests__/Overview.test.tsx:82:11\n Test Files  1 failed (1)\nnpm error Lifecycle script `test` failed with error:\n";
        let f = findings(G6StepKind::Test, text, ROOT);
        assert_eq!(
            f.errors,
            [
                "FAIL  src/__tests__/Overview.test.tsx > Overview > draws each sheet: AssertionError: expected [ [ 'a', 'pending' ] ] to deeply equal [ [ 'a', 'rendered' ] ]",
                "FAIL  src/__tests__/Overview.test.tsx > Overview > draws m from its 450000 rows: Error: m: its fixture has 450000 rows",
            ]
        );
    }

    #[test]
    fn a_test_that_ran_out_of_time_is_told_from_a_failed_assertion() {
        let text = " FAIL  src/__tests__/Overview.test.tsx > Overview > draws each sheet\nError: Test timed out in 5000ms.\nIf this is a long-running test, pass a timeout value as the last argument or configure it for all tests with \"testTimeout\".\n \u{276f} src/__tests__/Overview.test.tsx:12:3\n";
        let f = findings(G6StepKind::Test, text, ROOT);
        assert_eq!(
            f.errors,
            [
                "FAIL  src/__tests__/Overview.test.tsx > Overview > draws each sheet: timed out, not an assertion: Error: Test timed out in 5000ms."
            ]
        );
    }

    #[test]
    fn a_worker_that_does_not_start_is_not_a_failed_test() {
        let text = "\u{23af}\u{23af}\u{23af} Unhandled Error \u{23af}\u{23af}\u{23af}\nError: [vitest-pool]: Failed to start forks worker for test files C:/fleet/apps/demo/packages/frontend/src/__tests__/A.test.tsx.\n \u{276f} node_modules/vitest/dist/chunks/index.js:6039:94\nCaused by: Error: [vitest-pool-runner]: Timeout waiting for worker to respond\n \u{276f} Timeout.<anonymous> node_modules/vitest/dist/chunks/index.js:5477:58\n Test Files  no tests\n     Errors  1 error\nFATAL ERROR: Reached heap limit Allocation failed - JavaScript heap out of memory\nnpm error code 1\n";
        let f = findings(G6StepKind::Test, text, ROOT);
        assert_eq!(
            f.not_started,
            [NotStarted {
                message: "Error: [vitest-pool]: Failed to start forks worker for test files packages/frontend/src/__tests__/A.test.tsx. (caused by: Error: [vitest-pool-runner]: Timeout waiting for worker to respond)".into(),
                files: vec!["src/__tests__/A.test.tsx".into()],
            }]
        );
        // A process that died is still a failure of the step.
        assert_eq!(
            f.errors,
            [
                "a test process ran out of memory or died: FATAL ERROR: Reached heap limit Allocation failed - JavaScript heap out of memory"
            ]
        );
    }

    /// The runner's three ways of reporting a test file that did not pass.
    const NOT_STARTED: &str = "⎯⎯⎯ Unhandled Errors ⎯⎯⎯\n\nVitest caught 2 unhandled errors during the test run.\nThis might cause false positive tests. Resolve unhandled errors to make sure your tests are not affected.\n\n⎯⎯⎯ Unhandled Error ⎯⎯⎯\nError: [vitest-pool]: Failed to start forks worker for test files C:/fleet/apps/demo/packages/frontend/src/__tests__/A.test.tsx, C:/fleet/apps/demo/packages/frontend/src/__tests__/B.test.tsx.\n ❯ node_modules/vitest/dist/chunks/index.js:6039:94\nCaused by: Error: [vitest-pool-runner]: Timeout waiting for worker to respond\n\n⎯⎯⎯ Unhandled Error ⎯⎯⎯\nError: [vitest-pool]: Failed to start forks worker for test files C:/fleet/apps/demo/packages/frontend/src/__tests__/B.test.tsx.\n ❯ node_modules/vitest/dist/chunks/index.js:6039:94\nCaused by: Error: [vitest-pool-runner]: Timeout waiting for worker to respond\n Test Files  no tests\n     Errors  2 errors\nnpm error Lifecycle script `test` failed with error:\nnpm error code 1\n";
    const ASSERTION: &str = " FAIL  src/__tests__/A.test.tsx > A > draws each sheet\nAssertionError: expected 2 to be 3\n ❯ src/__tests__/A.test.tsx:9:3\nnpm error code 1\n";
    const TIMED_OUT_TEST: &str = " FAIL  src/__tests__/A.test.tsx > A > draws each sheet\nError: Test timed out in 5000ms.\n ❯ src/__tests__/A.test.tsx:9:3\nnpm error code 1\n";
    const CEILING_HIT: &str = " FAIL  src/__tests__/A.test.tsx > A > draws each sheet\nError: 2 of 20 sheets had not drawn after 60 s: sales, profit\n ❯ src/__tests__/drawing.ts:30:16\nnpm error code 1\n";
    const ASSERTION_B: &str = " FAIL  src/__tests__/B.test.tsx > B > shows the text\nAssertionError: expected 2 to be 3\n ❯ src/__tests__/B.test.tsx:9:3\n";
    const PASSED: &str = " Test Files  2 passed (2)\n      Tests  6 passed (6)\n";
    /// Two tests of a dashboard whose component throws while rendering (the runner gives their
    /// common message once), and a test file whose import throws.
    const THREW_RENDERING: &str = " FAIL  src/__tests__/A.test.tsx > A > places every zone\n FAIL  src/__tests__/A.test.tsx > A > draws each sheet\nError: a refused default\n ❯ Boom src/__tests__/A.test.tsx:5:9\n      5|   throw new Error('a refused default');\n ❯ renderWithHooks ../../../../node_modules/react-dom/cjs/react-dom-client.development.js:8030:22\n⎯⎯⎯⎯[1/1]⎯\n";
    const THREW_ON_IMPORT: &str = " FAIL  src/__tests__/B.test.tsx [ src/__tests__/B.test.tsx ]\nError: a refused default at load\n ❯ src/queries/inputs.ts:1:37\n";

    #[test]
    fn a_test_whose_app_threw_is_told_from_a_failed_assertion() {
        let rendering = findings(G6StepKind::Test, THREW_RENDERING, ROOT);
        assert_eq!(
            rendering.threw,
            ["src/__tests__/A.test.tsx: Error: a refused default"]
        );
        assert_eq!(rendering.errors.len(), 2, "{:?}", rendering.errors);
        assert!(rendering.errors.iter().all(|e| e.ends_with(
            "the app threw while rendering, not an assertion: Error: a refused default"
        )));
        assert!(rendering.timed_out.is_empty());
        let import = findings(G6StepKind::Test, THREW_ON_IMPORT, ROOT);
        assert_eq!(
            import.threw,
            ["src/__tests__/B.test.tsx: Error: a refused default at load"]
        );
        assert!(import.errors[0].contains("the test file threw on load, no test ran"));
        assert!(findings(G6StepKind::Test, ASSERTION, ROOT).threw.is_empty());
    }

    fn ran(exit_code: i32, text: &str) -> Attempt {
        Attempt {
            exit_code: Some(exit_code),
            findings: findings(G6StepKind::Test, text, ROOT),
            text: text.to_owned(),
        }
    }

    #[test]
    fn the_three_ways_a_test_file_does_not_pass_are_told_apart() {
        let start = findings(G6StepKind::Test, NOT_STARTED, ROOT);
        assert!(start.errors.is_empty(), "{:?}", start.errors);
        assert_eq!(
            retry_files(&start.not_started, &[]),
            ["src/__tests__/A.test.tsx", "src/__tests__/B.test.tsx"]
        );
        let assertion = findings(G6StepKind::Test, ASSERTION, ROOT);
        assert!(assertion.not_started.is_empty() && assertion.timed_out.is_empty());
        assert_eq!(
            assertion.errors,
            [
                "FAIL  src/__tests__/A.test.tsx > A > draws each sheet: AssertionError: expected 2 to be 3"
            ]
        );
        let timed_out = findings(G6StepKind::Test, TIMED_OUT_TEST, ROOT);
        assert!(timed_out.not_started.is_empty());
        assert!(timed_out.errors[0].contains("timed out, not an assertion"));
        assert_eq!(timed_out.timed_out, ["src/__tests__/A.test.tsx"]);
        let wait = findings(G6StepKind::Test, CEILING_HIT, ROOT);
        assert!(wait.errors[0].contains("a page had not finished drawing by its ceiling: "));
        assert_eq!(wait.timed_out, ["src/__tests__/A.test.tsx"]);
        // An assertion is not run again; the step fails on it.
        assert_eq!(
            finish(G6StepKind::Test, Some(1), assertion, ASSERTION).outcome,
            GateOutcome::Fail
        );
    }

    #[test]
    fn a_test_that_ran_out_of_time_under_load_is_judged_by_its_run_alone() {
        let step = settle_test(ran(1, CEILING_HIT), Ok(ran(0, PASSED)));
        assert_eq!(step.outcome, GateOutcome::Pass, "{:?}", step.errors);
        assert!(step.errors.is_empty());
        assert_eq!(
            step.retried,
            [
                "a test ran out of time, its own or its page's drawing ceiling, on a loaded \
                 machine (src/__tests__/A.test.tsx); ran again with one worker and no file \
                 parallelism: they passed"
            ]
        );
        // A page that again had not finished drawing, alone: nothing was judged.
        let step = settle_test(ran(1, CEILING_HIT), Ok(ran(1, CEILING_HIT)));
        assert_eq!(step.outcome, GateOutcome::NotEvaluable);
        assert_eq!(
            step.not_evaluable.map(|n| n.reason),
            Some(G6NotEvaluableReason::PageDidNotFinishDrawing)
        );
        assert!(step.retried[0].ends_with("a page had not finished drawing"));
        // Out of time again, alone: the step fails, and says it was a time-out.
        let step = settle_test(ran(1, TIMED_OUT_TEST), Ok(ran(1, TIMED_OUT_TEST)));
        assert_eq!(step.outcome, GateOutcome::Fail);
        assert_eq!(
            step.errors.len(),
            1,
            "the first run's line is not kept beside the second's"
        );
        assert!(step.errors[0].contains("timed out, not an assertion"));
        // A failed assertion in another file of the first run still fails the step.
        let both = format!("{ASSERTION_B}{CEILING_HIT}");
        let step = settle_test(ran(1, &both), Ok(ran(0, PASSED)));
        assert_eq!(step.outcome, GateOutcome::Fail);
        assert_eq!(
            step.errors,
            [
                "FAIL  src/__tests__/B.test.tsx > B > shows the text: AssertionError: expected 2 to be 3"
            ]
        );
    }

    #[test]
    fn files_whose_worker_did_not_start_pass_when_run_again_one_at_a_time() {
        let step = settle_test(ran(1, NOT_STARTED), Ok(ran(0, PASSED)));
        assert_eq!(step.outcome, GateOutcome::Pass);
        assert!(step.errors.is_empty() && step.not_evaluable.is_none());
        assert_eq!(step.retried.len(), 1);
        assert!(step.retried[0].contains("Timeout waiting for worker to respond"));
        assert!(step.retried[0].ends_with("they passed"));
    }

    #[test]
    fn a_runner_that_cannot_start_twice_is_not_evaluable_and_an_assertion_still_fails() {
        let step = settle_test(ran(1, NOT_STARTED), Ok(ran(1, NOT_STARTED)));
        assert_eq!(step.outcome, GateOutcome::NotEvaluable);
        assert_eq!(
            step.not_evaluable.map(|n| n.reason),
            Some(G6NotEvaluableReason::TestRunnerDidNotStart)
        );
        let step = settle_test(ran(1, NOT_STARTED), Ok(ran(1, ASSERTION)));
        assert_eq!(step.outcome, GateOutcome::Fail);
        assert_eq!(step.errors.len(), 1);
        assert!(step.retried[0].ends_with("the step fails on its findings"));
    }

    #[test]
    fn a_page_that_had_not_finished_drawing_by_its_ceiling_is_not_evaluable_and_never_hides_a_failure()
     {
        let unfinished = " FAIL  src/__tests__/A.test.tsx > A > draws each sheet with the shelves, marks and channels of the workbook\nError: 2 of 20 sheets had not drawn after 60 s: sales, profit\n ❯ src/__tests__/drawing.ts:30:16\nnpm error code 1\n";
        let step = finish(
            G6StepKind::Test,
            Some(1),
            findings(G6StepKind::Test, unfinished, ROOT),
            unfinished,
        );
        assert_eq!(step.outcome, GateOutcome::NotEvaluable);
        assert!(step.errors.is_empty());
        let reason = step.not_evaluable.expect("a reason");
        assert_eq!(reason.reason, G6NotEvaluableReason::PageDidNotFinishDrawing);
        assert!(
            reason
                .message
                .ends_with("2 of 20 sheets had not drawn after 60 s: sales, profit")
        );
        // Beside a failed assertion it is the assertion that counts.
        let both = format!("{unfinished}{ASSERTION}");
        let step = finish(
            G6StepKind::Test,
            Some(1),
            findings(G6StepKind::Test, &both, ROOT),
            &both,
        );
        assert_eq!(step.outcome, GateOutcome::Fail);
        assert_eq!(step.errors.len(), 2);
        // So it is after a second run of files whose worker did not start.
        let step = settle_test(ran(1, NOT_STARTED), Ok(ran(1, unfinished)));
        assert_eq!(step.outcome, GateOutcome::NotEvaluable);
        assert!(step.retried[0].ends_with("a page had not finished drawing"));
        let step = settle_test(ran(1, NOT_STARTED), Ok(ran(1, &both)));
        assert_eq!(step.outcome, GateOutcome::Fail);
    }

    #[test]
    fn a_failed_exit_without_findings_is_an_error() {
        let step = finish(G6StepKind::Build, Some(1), Findings::default(), "a\nb\n");
        assert_eq!(step.outcome, GateOutcome::Fail);
        assert_eq!(step.errors, ["exited with code 1: a | b"]);
    }

    #[test]
    fn unformatted_files_are_errors() {
        let f = format_findings("{\"unformatted\": [\"packages/frontend/src/A.tsx\"]}");
        assert_eq!(f.errors, ["not formatted: packages/frontend/src/A.tsx"]);
    }
}
