//! `repair brief`: one bounded Markdown brief for one item of [`super::list`], for a finishing
//! agent. It says what Tableau shows against what the app shows (at most [`MAX_ROWS`] rows), the
//! files to look at and the emitted tests that pin them, where the component library draws that
//! kind of difference ([`super::notes`]), what the blocker page says to do, what must not be
//! edited, and the command that re-checks only this item.
//!
//! The brief is deterministic: the same run and program give the same text, with paths relative
//! to the app and no timestamps. With redaction, the values a workbook holds (members in Tableau's rows and
//! in the gates' readings) are replaced by placeholders numbered by first appearance; numbers,
//! colours, dates and the app's own names (dashboards, worksheets, fields) are kept.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::Path;

use rfm_ir::app::{AppInput, QueryFieldRole, QueryFieldType, QueryModule};
use rfm_ir::gates::{DataMode, DifferenceDirection};
use rfm_ir::plan::Remedy;
use rfm_ir::workbook::Workbook;
use serde_json::Value;

use super::findings::{self, Finding, ItemClass};
use super::notes::{self, Note};
use super::{Inputs, Item, definition, locate};
use crate::{Error, util};

/// The most rows of differences, or of Tableau's data, a brief shows.
pub const MAX_ROWS: usize = 20;

/// The most characters of one cell; longer cells end with `…`.
const MAX_CELL: usize = 160;

/// The page an agent is given along with a brief.
pub const INSTRUCTION_PAGE: &str = "docs/user/finishing-with-an-agent.md";

const BLOCKERS_TEXT: &str = include_str!("../../../../docs/user/blockers.md");

/// Where an app's query modules are.
pub(crate) const QUERIES: &str = "packages/frontend/src/queries/";

/// Writes the brief of item `id` of the run or assembled app at `dir`.
///
/// # Errors
///
/// As [`locate`]; [`Error::Usage`] when the run has no item `id`, or the item has no brief (the
/// message says why).
pub fn brief(
    dir: &Path,
    id: &str,
    redact: bool,
    workbook: Option<&Path>,
    capture: Option<&Path>,
    evidence: Option<&Path>,
) -> Result<String, Error> {
    let inputs = locate(dir)?;
    let items = super::items(&inputs);
    let Some(item) = items.iter().find(|i| i.id == id) else {
        return Err(Error::Usage(format!(
            "{} has no item {id}: `rayfin-migrate repair list {}` lists its items",
            dir.display(),
            dir.display()
        )));
    };
    if !item.brief {
        return Err(Error::Usage(format!(
            "{id} has no brief: {}",
            item.reason.as_deref().unwrap_or("it is listed only")
        )));
    }
    let workbook = workbook.map(|path| open(path, &inputs)).transpose()?;
    if let Some(path) = capture {
        super::check::same_capture(path, &inputs)?;
    }
    if let Some(path) = evidence {
        super::check::same_evidence(path, &inputs)?;
    }
    Ok(render(
        item,
        &inputs,
        workbook.as_ref(),
        &dir.display().to_string(),
        (capture, evidence),
        redact,
        &Checker::this(&inputs)?,
    ))
}

/// The program the brief's check command names, and why it cannot judge the item when it cannot.
pub(crate) struct Checker {
    /// The command that starts it: this program's path, the one a check must run.
    pub program: String,
    /// Why this program cannot judge the run's item again ([`super::check`]): it did not make the
    /// run.
    pub refused: Option<String>,
}

impl Checker {
    /// This program, judged against the run.
    fn this(inputs: &Inputs) -> Result<Self, Error> {
        let exe = std::env::current_exe().map_err(Error::io("find", Path::new("this program")))?;
        let path = exe.display().to_string();
        let path = path
            .strip_prefix(r"\\?\")
            .map_or(path.clone(), str::to_owned);
        let program = if path.chars().any(char::is_whitespace) {
            format!("& \"{path}\"")
        } else {
            path
        };
        let refused = match inputs.source {
            super::Source::Run => super::check::other_evaluator(inputs, &crate::evaluator()?),
            super::Source::App => None,
        };
        Ok(Self { program, refused })
    }

    /// `rayfin-migrate`, which may judge the item.
    #[cfg(test)]
    pub(crate) fn plain() -> Self {
        Self {
            program: "rayfin-migrate".into(),
            refused: None,
        }
    }
}

/// Reads the workbook the run read: the same file, by its SHA-256 when the run names one.
fn open(path: &Path, inputs: &Inputs) -> Result<Workbook, Error> {
    if let Some(expected) = &inputs.workbook_sha256 {
        let actual = util::sha256(&util::read(path)?);
        if &actual != expected {
            return Err(Error::Usage(format!(
                "{} is not the workbook the run read: its SHA-256 is {actual}, the run's {expected}",
                path.display()
            )));
        }
    }
    let raw = rfm_tableau::open(path)
        .map_err(|e| Error::Usage(format!("cannot read {}: {e}", path.display())))?;
    let extraction = rfm_tableau::extract_with(&raw, &rfm_tableau::ExtractOptions::default())
        .map_err(|e| Error::Usage(format!("cannot read {}: {e}", path.display())))?;
    Ok(extraction.workbook)
}

/// The brief of `item`; `dir` is the directory, and `given` the oracle capture and Tableau's
/// rendered view, as the check command names them.
pub(crate) fn render(
    item: &Item,
    inputs: &Inputs,
    workbook: Option<&Workbook>,
    dir: &str,
    given: (Option<&Path>, Option<&Path>),
    redact: bool,
    checker: &Checker,
) -> String {
    let (capture, evidence) = given;
    let (args, unfilled) = super::check::check_args(inputs, item, capture, evidence);
    let check = format!("{} repair check {dir} {args}", checker.program);
    let input = inputs.input.as_ref();
    let mut r = Redact::new(redact, input);
    let mut out = String::new();
    let _ = writeln!(out, "# Repair brief {}\n", item.id);
    let _ = writeln!(out, "**The job:** {}\n", size(item));
    let what = match item.kind.as_deref() {
        Some(kind) => format!("`{}` / `{}` / `{kind}`", item.gate, item.check),
        None => format!("`{}` / `{}`", item.gate, item.check),
    };
    let _ = writeln!(
        out,
        "App `{}`. {}: {what}, {} on {}{}.",
        inputs.package,
        class_title(item.class),
        plural(item.checks, "failed check", "failed checks"),
        plural(item.subjects.len(), "subject", "subjects"),
        modes_text(&item.modes)
    );
    let _ = writeln!(
        out,
        "\nRe-check with `{check}` (gates: {}). Read `{INSTRUCTION_PAGE}` of the tool's \
         repository first, if you have not.",
        item.recheck.join(", ")
    );
    let unfilled = (!unfilled.is_empty()).then(|| {
        format!(
            "the brief was written without the files the run read, so its check command holds a \
             placeholder for {}: write the brief again with them",
            unfilled
                .iter()
                .map(|o| format!("`{o}`"))
                .collect::<Vec<_>>()
                .join(" and ")
        )
    });
    for why in checker.refused.iter().chain(&unfilled) {
        let _ = writeln!(
            out,
            "\n**This item cannot be checked as handed over:** {why}. Make no edit: stop and say \
             so in your result."
        );
    }
    if redact {
        out.push_str(
            "\nRedacted: the workbook's values are replaced by `‹t1›`, `‹t2›`, … in the gates' \
             readings and `‹m1›`, `‹m2›`, … in Tableau's rows and in the formulas', filters' and \
             parameters' literals, the same value by the same placeholder; numbers, colours, \
             dates, field names and the app's own names are kept.\n",
        );
    }
    what_differs(&mut out, item, inputs, workbook, dir, &mut r);
    subjects(&mut out, item, inputs);
    pictures(&mut out, item, inputs);
    files(&mut out, item, inputs);
    library(&mut out, item);
    blockers(&mut out, item, &mut r);
    out.push_str(DO_NOT_EDIT);
    done(&mut out, item, &check);
    out
}

/// How big the job is, in the tool's terms, so that an agent plans before it reads.
fn size(item: &Item) -> String {
    let worksheets: BTreeSet<&str> = item
        .subjects
        .iter()
        .filter_map(|s| s.worksheet.as_deref())
        .collect();
    let n = worksheets.len().max(1);
    match item.class {
        ItemClass::Query => {
            if n == 1 {
                "1 worksheet's query to write.".into()
            } else {
                format!("{n} worksheets' queries to write.")
            }
        }
        ItemClass::Data => format!(
            "{} whose rows must equal Tableau's.",
            plural(n, "query to correct", "queries to correct")
        ),
        _ => {
            let what = if item.class == ItemClass::Placeholder {
                "one part the app does not draw yet"
            } else {
                "one kind of difference"
            };
            let shapes = shapes(item);
            let counts: Vec<String> = shapes.iter().map(|(s, n)| format!("{s}: {n}")).collect();
            let spread = if shapes.len() == 1 {
                format!("in one chart shape ({})", counts.join(""))
            } else {
                format!(
                    "in {} chart shapes ({}); usually one fix per shape",
                    shapes.len(),
                    counts.join(", ")
                )
            };
            format!(
                "{what} on {} {spread}.",
                plural(item.subjects.len(), "subject", "subjects")
            )
        }
    }
}

/// The item's chart shapes in subject order, with how many subjects each has.
fn shapes(item: &Item) -> Vec<(&str, usize)> {
    let mut shapes: Vec<(&str, usize)> = Vec::new();
    for s in &item.subjects {
        let shape = s.shape.as_deref().unwrap_or("not a chart");
        match shapes.iter_mut().find(|(k, _)| *k == shape) {
            Some((_, n)) => *n += 1,
            None => shapes.push((shape, 1)),
        }
    }
    shapes
}

fn class_title(class: ItemClass) -> &'static str {
    match class {
        ItemClass::Difference => "A difference from Tableau",
        ItemClass::Data => "A query whose rows differ from Tableau's",
        ItemClass::Placeholder => "A part of the workbook the app does not draw yet",
        ItemClass::Query => "A worksheet without a query",
        ItemClass::Unserved => "A state a query module does not serve",
        ItemClass::Console => "Errors the page logged",
        ItemClass::NotEvaluated => "A gate left unevaluated",
        ItemClass::Recapture => "A check left unevaluated until the capture is taken again",
    }
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

fn mode_text(mode: DataMode) -> &'static str {
    match mode {
        DataMode::Fixture => "fixtures",
        DataMode::Live => "live",
    }
}

fn modes_text(modes: &[DataMode]) -> String {
    match modes {
        [] => String::new(),
        [DataMode::Fixture] => ", found with Tableau's data as fixtures".into(),
        [DataMode::Live] => ", found on the deployed model's data".into(),
        _ => ", found both with fixtures and on the deployed model's data".into(),
    }
}

fn what_differs(
    out: &mut String,
    item: &Item,
    inputs: &Inputs,
    workbook: Option<&Workbook>,
    dir: &str,
    r: &mut Redact,
) {
    out.push_str("\n## What differs\n\n");
    let order: BTreeMap<&str, usize> = item
        .subjects
        .iter()
        .enumerate()
        .map(|(i, s)| (s.subject.as_str(), i))
        .collect();
    let mut lines: Vec<&Finding> = item.lines.iter().collect();
    lines.sort_by_key(|f| order.get(f.subject.as_str()).copied().unwrap_or(usize::MAX));
    if item.gate == "g4c" && lines.iter().any(|f| f.at.is_some()) {
        differences(out, item, &lines, r);
    } else {
        messages(out, &lines, r);
    }
    if matches!(item.class, ItemClass::Query | ItemClass::Data) {
        let worksheets: BTreeSet<&str> = item
            .subjects
            .iter()
            .filter_map(|s| s.worksheet.as_deref())
            .collect();
        for worksheet in worksheets {
            query(out, inputs, workbook, worksheet, dir, r);
        }
    }
}

/// G4c's differences: one row per subject, place and readings, the modes merged.
fn differences(out: &mut String, item: &Item, lines: &[&Finding], r: &mut Redact) {
    let shape: BTreeMap<&str, &str> = item
        .subjects
        .iter()
        .filter_map(|s| Some((s.subject.as_str(), s.shape.as_deref()?)))
        .collect();
    let mut rows: Vec<(&Finding, BTreeSet<DataMode>)> = Vec::new();
    for f in lines {
        let same = |g: &&Finding| {
            g.subject == f.subject
                && g.at == f.at
                && g.expected == f.expected
                && g.actual == f.actual
                && g.direction == f.direction
        };
        if let Some((_, modes)) = rows.iter_mut().find(|(g, _)| same(g)) {
            modes.extend(f.mode);
        } else {
            rows.push((f, f.mode.into_iter().collect()));
        }
    }
    out.push_str(
        "In the readings, `<br>` is a line break and `⇥` a tab. \"Tableau\" is what Tableau's \
         rendered view shows; \"App\" what the app draws; \"Side\" which of them has what \
         differs, when the report records it.\n\n",
    );
    out.push_str(
        "| Subject | Shape | Where | Tableau | App | Side | Found |\n\
         |---|---|---|---|---|---|---|\n",
    );
    for (f, modes) in rows.iter().take(MAX_ROWS) {
        let found: Vec<&str> = modes.iter().map(|&m| mode_text(m)).collect();
        let side = match f.direction {
            Some(DifferenceDirection::MissingFromApp) => "missing from the app",
            Some(DifferenceDirection::NotInTableau) => "not in Tableau",
            Some(DifferenceDirection::Differs) => "both, differently",
            None => "",
        };
        let _ = writeln!(
            out,
            "| {} | {} | {} | {} | {} | {side} | {} |",
            cell(&f.subject),
            shape.get(f.subject.as_str()).copied().unwrap_or(""),
            cell(&r.text(f.at.as_deref().unwrap_or(""))),
            cell(&r.text(f.expected.as_deref().unwrap_or(""))),
            cell(&r.text(f.actual.as_deref().unwrap_or(""))),
            found.join(", ")
        );
    }
    if rows.len() > MAX_ROWS {
        let _ = writeln!(
            out,
            "\nAnd {} more rows like these, not shown.",
            rows.len() - MAX_ROWS
        );
    }
}

/// Another gate's lines: each distinct message once, with its subjects.
fn messages(out: &mut String, lines: &[&Finding], r: &mut Redact) {
    let mut seen: Vec<(String, Vec<&str>, BTreeSet<DataMode>)> = Vec::new();
    for f in lines {
        let message = f.message.clone().unwrap_or_default();
        if let Some((_, subjects, modes)) = seen.iter_mut().find(|(m, _, _)| m == &message) {
            if !subjects.contains(&f.subject.as_str()) {
                subjects.push(&f.subject);
            }
            modes.extend(f.mode);
        } else {
            seen.push((message, vec![&f.subject], f.mode.into_iter().collect()));
        }
    }
    for (message, subjects, modes) in seen.iter().take(MAX_ROWS) {
        let found: Vec<&str> = modes.iter().map(|&m| mode_text(m)).collect();
        let found = if found.is_empty() {
            String::new()
        } else {
            format!(" ({})", found.join(", "))
        };
        let names: Vec<String> = subjects.iter().map(|s| format!("`{s}`")).collect();
        let text = r.quoted(&super::normalise::first(message, 600));
        let text = if text.trim().is_empty() {
            "(no message)".to_owned()
        } else {
            text.lines().collect::<Vec<_>>().join("\n  ")
        };
        let _ = writeln!(out, "- {}{found}:\n  {text}", names.join(", "));
    }
    if seen.len() > MAX_ROWS {
        let _ = writeln!(
            out,
            "\nAnd {} more messages like these, not shown.",
            seen.len() - MAX_ROWS
        );
    }
}

/// What a worksheet's query must return, Tableau's rows, what the worksheet computes, what the
/// model offers and the tool's query to follow.
fn query(
    out: &mut String,
    inputs: &Inputs,
    workbook: Option<&Workbook>,
    worksheet: &str,
    dir: &str,
    r: &mut Redact,
) {
    let Some(input) = inputs.input.as_ref() else {
        return;
    };
    let Some(sheet) = input.sheets.iter().find(|s| s.name == worksheet) else {
        return;
    };
    let Some(q) = input.queries.iter().find(|q| q.sheet == sheet.id) else {
        return;
    };
    let _ = writeln!(
        out,
        "\n### What the query `{}` must return\n\n`{QUERIES}{}.dax` {}. `{}.ts` maps each field \
         of the sheet to a result column by name: the query must return these columns, in any \
         order.\n",
        q.name,
        q.name,
        if q.dax.is_some() {
            "holds the tool's query"
        } else {
            "holds a placeholder that fails when it runs: write the query there"
        },
        q.name
    );
    out.push_str("| Field | Result column | Type | Role | Title |\n|---|---|---|---|---|\n");
    for f in &q.fields {
        let _ = writeln!(
            out,
            "| `{}` | `{}` | {} | {} | {} |",
            f.key,
            cell(&f.column),
            match f.value_type {
                QueryFieldType::String => "text",
                QueryFieldType::Number => "number",
                QueryFieldType::Date => "date",
            },
            match f.role {
                QueryFieldRole::Dimension => "dimension",
                QueryFieldRole::Measure => "measure",
            },
            cell(&f.title)
        );
    }
    rows(out, input, &q.name, r);
    let definition = workbook.and_then(|wb| {
        wb.worksheets
            .iter()
            .find(|w| w.name == worksheet)
            .map(|w| (wb, w))
    });
    match definition {
        Some((wb, w)) => definition::worksheet(out, wb, w, r),
        None if workbook.is_some() => {
            let _ = writeln!(
                out,
                "\nThe workbook has no worksheet `{worksheet}`: its definition is not shown."
            );
        }
        None => out.push_str(
            "\nThe worksheet's definition (shelves, calculated fields with their formulas, \
             filters, parameters, sorts) is shown when the brief is written with `--workbook` \
             and the workbook the run read.\n",
        ),
    }
    definition::model(out, &inputs.design, q, definition, dir);
    let shape = |m: &QueryModule| {
        let name = input.sheets.iter().find(|s| s.id == m.sheet)?.name.as_str();
        findings::shape(Some(input), name)
    };
    definition::sibling_line(out, input, definition::sibling(input, q, shape));
}

/// Tableau's rows for query `name`, from the app's fixtures.
fn rows(out: &mut String, input: &AppInput, name: &str, r: &mut Redact) {
    let Some(fixture) = input.fixture(name) else {
        out.push_str("\nTableau's rows for it are not in the app's fixtures.\n");
        return;
    };
    if let Some(missing) = &fixture.missing {
        let _ = writeln!(
            out,
            "\nTableau's rows for it are not known: {}",
            r.quoted(&missing.message)
        );
        return;
    }
    let _ = writeln!(
        out,
        "\nTableau's rows (`packages/frontend/fixtures/{name}.json`, {} of {}); the check \
         compares the query's rows with all of them:\n",
        fixture.rows.len().min(MAX_ROWS),
        fixture.rows.len()
    );
    let header: Vec<String> = fixture.columns.iter().map(|c| cell(c)).collect();
    let _ = writeln!(
        out,
        "| {} |\n|{}",
        header.join(" | "),
        "---|".repeat(header.len())
    );
    for row in fixture.rows.iter().take(MAX_ROWS) {
        let cells: Vec<String> = row.iter().map(|v| cell(&r.value(v))).collect();
        let _ = writeln!(out, "| {} |", cells.join(" | "));
    }
    if !fixture.missing_columns.is_empty() {
        let _ = writeln!(
            out,
            "\nTableau's rows do not carry {}: their cells say nothing about what Tableau shows.",
            fixture
                .missing_columns
                .iter()
                .map(|c| format!("`{c}`"))
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
}

fn subjects(out: &mut String, item: &Item, inputs: &Inputs) {
    out.push_str(
        "\n## Subjects, by chart shape\n\nEach subject with the files that draw it (relative to \
         the app).\n",
    );
    let look = is_look(item);
    let mut shape_at: Option<&str> = None;
    for s in &item.subjects {
        let shape = s.shape.as_deref().unwrap_or("not a chart");
        if shape_at != Some(shape) {
            let n = item
                .subjects
                .iter()
                .filter(|t| t.shape.as_deref().unwrap_or("not a chart") == shape)
                .count();
            let _ = writeln!(out, "\n{shape} ({n}):\n");
            shape_at = Some(shape);
        }
        let files: Vec<String> = subject_files(item, inputs, &s.subject)
            .into_iter()
            .filter(|f| !(look && f.starts_with(QUERIES)))
            .map(|f| format!("`{f}`"))
            .collect();
        let worksheet = match &s.worksheet {
            Some(w) if *w != s.subject => format!(" (worksheet `{w}`)"),
            _ => String::new(),
        };
        let files = if files.is_empty() {
            "no file in the source map".to_owned()
        } else {
            files.join(", ")
        };
        let _ = writeln!(out, "- `{}`{worksheet}: {files}", s.subject);
    }
}

/// Whether the item is about how the app looks, not about its queries.
fn is_look(item: &Item) -> bool {
    matches!(item.class, ItemClass::Difference | ItemClass::Placeholder) && item.check != "tooltips"
}

/// The files of the source map that draw `subject`, as [`super::files_of`] finds them.
fn subject_files(item: &Item, inputs: &Inputs, subject: &str) -> Vec<String> {
    let nodes: BTreeSet<&str> = item
        .lines
        .iter()
        .filter(|f| f.subject == subject)
        .flat_map(|f| f.nodes.iter().map(String::as_str))
        .collect();
    super::files_of(&inputs.map, &nodes, &BTreeSet::new()).0
}

/// Where the screenshots of the subjects' dashboards are, with each subject zone's number on
/// the side-by-side picture.
fn pictures(out: &mut String, item: &Item, inputs: &Inputs) {
    if !is_look(item) {
        return;
    }
    let mut dashboards: Vec<&str> = Vec::new();
    for s in &item.subjects {
        if let Some(d) = s.dashboard.as_deref()
            && !dashboards.contains(&d)
        {
            dashboards.push(d);
        }
    }
    let mut lines: Vec<String> = Vec::new();
    for name in dashboards {
        let Some(similarity) = inputs.g4c.iter().find_map(|(_, report)| {
            report
                .dashboards
                .iter()
                .find(|d| d.dashboard == name)
                .and_then(|d| d.similarity.as_ref())
        }) else {
            continue;
        };
        let exists = |p: &Option<String>| {
            p.as_deref()
                .filter(|p| inputs.dir.join(p).is_file())
                .map(|p| format!("`{}`", inputs.dir.join(p).display()))
        };
        let Some(picture) = exists(&similarity.picture) else {
            continue;
        };
        let mut numbers: Vec<(u32, String)> = item
            .subjects
            .iter()
            .filter(|s| s.dashboard.as_deref() == Some(name))
            .filter_map(|s| {
                let zone = s.zone.as_deref()?;
                let z = similarity.zones.iter().find(|z| z.zone == zone)?;
                (z.rank > 0).then(|| (z.rank, format!("{} `{}`", z.rank, s.subject)))
            })
            .collect();
        numbers.sort();
        let numbers: Vec<String> = numbers.into_iter().map(|(_, n)| n).collect();
        let mut line = format!("- `{name}`: {picture}");
        if let Some(app) = exists(&similarity.app_screenshot) {
            let _ = write!(line, "; the app alone {app}");
        }
        if !numbers.is_empty() {
            let _ = write!(line, ". Numbered on the picture: {}", numbers.join(", "));
        }
        lines.push(line);
    }
    if lines.is_empty() {
        return;
    }
    out.push_str(
        "\n## The pictures\n\nTableau, the app and their difference side by side, zones outlined \
         and numbered worst first. No need to open them if you cannot read images.\n\n",
    );
    for line in lines {
        let _ = writeln!(out, "{line}");
    }
}

fn files(out: &mut String, item: &Item, inputs: &Inputs) {
    let look = is_look(item);
    let named: BTreeSet<String> = item
        .subjects
        .iter()
        .flat_map(|s| subject_files(item, inputs, &s.subject))
        .collect();
    let mut queries: BTreeSet<&str> = BTreeSet::new();
    let mut others: Vec<&str> = Vec::new();
    for f in &item.files {
        if look && let Some(name) = f.strip_prefix(QUERIES) {
            // A difference of look is rarely in a query: its modules are named in one line.
            queries.insert(name.rsplit_once('.').map_or(name, |(stem, _)| stem));
        } else if !named.contains(f) {
            others.push(f);
        }
    }
    if item.files.is_empty() && item.tests.is_empty() {
        out.push_str(
            "\n## Files and tests\n\nThe app's source map names no file for these subjects.\n",
        );
        return;
    }
    if others.is_empty() && queries.is_empty() && item.tests.is_empty() {
        return;
    }
    out.push_str("\n## Files and tests\n");
    if !others.is_empty() {
        out.push_str("\nAlso concerned, for no one subject:\n\n");
        for f in others {
            let _ = writeln!(out, "- `{f}`");
        }
    }
    if !queries.is_empty() {
        let names: Vec<String> = queries.iter().map(|q| format!("`{q}`")).collect();
        let _ = writeln!(
            out,
            "\nThe queries behind them, in `{QUERIES}` (`.dax` and `.ts`), are rarely where a \
             difference of look is: {}.",
            names.join(", ")
        );
    }
    if !item.tests.is_empty() {
        out.push_str(
            "\nThe emitted tests that pin them; when a fix changes what a chart shows on \
             purpose, update the test's expectation with it:\n\n",
        );
        for t in &item.tests {
            let _ = writeln!(out, "- `{t}`");
        }
    }
}

fn library(out: &mut String, item: &Item) {
    if !matches!(item.gate.as_str(), "g4b" | "g4c") {
        return;
    }
    out.push_str("\n## Where the component library draws it\n\n");
    let kind = if item.gate == "g4c" {
        item.kind.as_deref()
    } else {
        None
    };
    match notes::note(&item.gate, &item.check, kind) {
        Some(n) => note(out, n),
        None => out.push_str(
            "No note yet for this kind. Read the component the sheet uses in the library's \
             source, and report what you learn with your result.\n",
        ),
    }
}

fn note(out: &mut String, n: &Note) {
    let _ = writeln!(
        out,
        "- Component: `{}` (`{}` in the tool's repository; a fleet holds a built copy under \
         `packages/kit/`).\n- Option: {}\n- Rule: {}\n- Fix: {}.",
        n.component,
        n.file,
        n.option,
        n.rule,
        n.fix.advice()
    );
}

fn blockers(out: &mut String, item: &Item, r: &mut Redact) {
    if item.blockers.is_empty() {
        return;
    }
    out.push_str("\n## What the blocker page says\n\n");
    let mut used: BTreeSet<Remedy> = BTreeSet::new();
    for b in &item.blockers {
        used.extend(b.remedies.iter().copied());
        let anchor = b.page.rsplit_once('#').map_or("", |(_, a)| a);
        let todo = match page_row(anchor) {
            Some((what, todo)) => format!("{what} What to do: {}", r.quoted(&todo)),
            None => {
                let marks: Vec<&str> = b.remedies.iter().map(|m| m.mark()).collect();
                format!("What to do: {}.", marks.join(", "))
            }
        };
        let _ = writeln!(out, "- `{}` (`{}`): {todo}", b.name, b.page);
    }
    if !used.is_empty() {
        out.push_str("\nWhat the page's words mean:\n\n");
        for remedy in used {
            if let Some(meaning) = remedy_meaning(remedy.mark()) {
                let _ = writeln!(out, "- {}: {meaning}", remedy.mark());
            }
        }
    }
    if item
        .blockers
        .iter()
        .any(|b| !b.remedies.contains(&Remedy::ByHand))
    {
        out.push_str("\nA blocker not marked \"by hand\" has no edit in the app: leave it.\n");
    }
}

/// The meaning the blocker page gives a remedy's word, from its legend (`| **by hand** | … |`).
fn remedy_meaning(mark: &str) -> Option<String> {
    let head = format!("| **{mark}** | ");
    let line = BLOCKERS_TEXT.lines().find(|l| l.starts_with(&head))?;
    Some(
        line[head.len()..]
            .trim()
            .trim_end_matches('|')
            .trim()
            .to_owned(),
    )
}

/// The description and "What to do" cells of the blocker page's row anchored `anchor`.
fn page_row(anchor: &str) -> Option<(String, String)> {
    let tag = format!("<a id=\"{anchor}\"></a>");
    let line = BLOCKERS_TEXT.lines().find(|l| l.contains(&tag))?;
    let cells: Vec<&str> = line.trim().trim_matches('|').split(" | ").collect();
    let [.., what, todo] = cells.as_slice() else {
        return None;
    };
    Some((what.trim().to_owned(), todo.trim().replace("**", "")))
}

const DO_NOT_EDIT: &str = "\n## Do not edit\n\n\
- `migration/`: the source map and the tool's records.\n\
- `packages/frontend/fixtures/`: Tableau's rows, which the gates compare with. A fixture changed \
  to match the app hides a broken app.\n\
- Any `package.json`, lockfile, `.npmrc` or dependency, and the fleet's `catalog/`.\n\
- The component library (`packages/kit/` in a fleet): when it cannot draw what Tableau draws, \
  stop and report a library gap instead of working round it in the app.\n\
- `accepted-deviations.yaml`: only a person writes it. Never create, edit or propose an entry.\n\
- The gates' reports and the scorecard.\n\
- No workspace, item or tenant id, and no token, goes into any file.\n\n\
Everything else of the app is yours to edit. When the workbook is migrated again, the tool merges \
your edits with its new output three ways; lines it changes too come back as conflicts for a \
person to resolve.\n";

fn done(out: &mut String, item: &Item, check: &str) {
    out.push_str("\n## When it is done\n\n");
    let _ = writeln!(
        out,
        "Run `{check}`. It exits 0 when this item passes and \
         nothing that passed before fails; stop then."
    );
    if item.recheck.iter().any(|g| g == "g1") {
        out.push_str(
            "\nThis check runs the worksheet's query on a semantic model in Fabric that holds \
             the worksheet's columns, and compares its rows with Tableau's (gate G1). Without \
             Fabric or such a model it reads \"not finished: needs a model\" (exit 5), never \
             pass: say so in your result, with the query you wrote. A query that runs is not \
             enough.\n",
        );
    }
    if item.recheck.iter().any(|g| g == "domains") {
        out.push_str(
            "\nThe filter control's values are judged again only by `rayfin-migrate run`, which \
             runs the control's query on the model: this check reads \"not finished\" (exit 5) \
             for it, which is not a failed repair. Say so in your result, with the query you \
             changed, and leave the run to a person.\n",
        );
    }
    out.push_str(
        "\nStop and report instead, without further edits, when the fix needs something the app \
         cannot do (a library gap: say which component and what it would need), or an edit to a \
         file listed under \"Do not edit\".\n",
    );
}

/// A table cell: `|` escaped, line breaks as `<br>`, tabs as `⇥`, at most [`MAX_CELL`]
/// characters.
pub(crate) fn cell(text: &str) -> String {
    let mut s: String = text
        .replace('|', "\\|")
        .replace("\r\n", "<br>")
        .replace('\n', "<br>")
        .replace('\t', "⇥");
    if s.chars().count() > MAX_CELL {
        s = s.chars().take(MAX_CELL - 1).collect::<String>() + "…";
    }
    s
}

/// The words a gate's readings are written in, kept by redaction (lowercase).
const VOCABULARY: &[&str] = &[
    "a",
    "absent",
    "against",
    "all",
    "an",
    "and",
    "app",
    "app's",
    "april",
    "area",
    "are",
    "at",
    "aug",
    "august",
    "axes",
    "axis",
    "bar",
    "bold",
    "book",
    "border",
    "bottom",
    "by",
    "characters",
    "circle",
    "colour",
    "colours",
    "column",
    "columns",
    "control",
    "count",
    "dashboard",
    "dec",
    "december",
    "divider",
    "draws",
    "dropdown",
    "entries",
    "entry",
    "feb",
    "february",
    "field",
    "fields",
    "fill",
    "font",
    "for",
    "frame",
    "friday",
    "from",
    "gantt",
    "grid",
    "guide",
    "has",
    "header",
    "headers",
    "height",
    "in",
    "is",
    "italic",
    "jan",
    "january",
    "jul",
    "july",
    "jun",
    "june",
    "label",
    "labels",
    "left",
    "legend",
    "level",
    "light",
    "line",
    "lines",
    "list",
    "map",
    "mar",
    "march",
    "mark",
    "marker",
    "markers",
    "max",
    "may",
    "median",
    "medium",
    "members",
    "min",
    "missing",
    "mode",
    "monday",
    "more",
    "multiple",
    "nearest",
    "no",
    "none",
    "normal",
    "not",
    "nov",
    "november",
    "oct",
    "october",
    "of",
    "offered",
    "on",
    "one",
    "or",
    "pane",
    "panes",
    "per",
    "pie",
    "point",
    "polygon",
    "q1",
    "q2",
    "q3",
    "q4",
    "ramp",
    "range",
    "reading",
    "readouts",
    "regular",
    "reported",
    "right",
    "row",
    "rows",
    "rule",
    "ruler",
    "s",
    "sample",
    "saturday",
    "scale",
    "search",
    "semibold",
    "sep",
    "september",
    "shape",
    "shown",
    "side",
    "single",
    "size",
    "slider",
    "square",
    "sunday",
    "swatch",
    "tableau",
    "text",
    "than",
    "the",
    "these",
    "thickness",
    "this",
    "thursday",
    "tick",
    "ticks",
    "title",
    "titles",
    "to",
    "tooltip",
    "tooltips",
    "top",
    "tuesday",
    "value",
    "values",
    "visible",
    "wednesday",
    "weight",
    "width",
    "with",
    "worksheet",
    "wrapped",
    "zero",
    "zone",
    "δe",
];

/// Units a number may carry.
const UNITS: &[&str] = &["px", "pt", "k", "m", "b", "bn", "t", "s", "ms", "x"];

/// Redaction of a brief, numbering each value by its first appearance.
pub(crate) struct Redact {
    on: bool,
    keep: BTreeSet<String>,
    /// The app's names whole, lowercased: a cell of Tableau's rows that is one is kept.
    names: BTreeSet<String>,
    tokens: BTreeMap<String, String>,
    members: BTreeMap<String, String>,
}

impl Redact {
    pub(crate) fn new(on: bool, input: Option<&AppInput>) -> Self {
        let mut keep: BTreeSet<String> = VOCABULARY.iter().map(|w| (*w).to_owned()).collect();
        let mut whole = BTreeSet::new();
        if let Some(input) = input {
            let mut names: Vec<&str> = vec![input.app.title.as_str()];
            names.extend(input.dashboards.iter().map(|d| d.name.as_str()));
            names.extend(input.sheets.iter().map(|s| s.name.as_str()));
            for q in &input.queries {
                names.extend(q.fields.iter().map(|f| f.title.as_str()));
                names.extend(q.fields.iter().map(|f| f.column.as_str()));
            }
            for name in names {
                keep.extend(words(name).map(|(_, w)| w.to_lowercase()));
                whole.insert(name.to_lowercase());
            }
        }
        Self {
            on,
            keep,
            names: whole,
            tokens: BTreeMap::new(),
            members: BTreeMap::new(),
        }
    }

    /// A gate's reading: each word that is not the gates' vocabulary, a unit or one of the
    /// app's names becomes `‹tN›`.
    pub(crate) fn text(&mut self, text: &str) -> String {
        if !self.on {
            return text.to_owned();
        }
        let mut out = String::with_capacity(text.len());
        let mut last = 0;
        for (at, word) in words(text) {
            out.push_str(&text[last..at]);
            last = at + word.len();
            let colour = text[..at].ends_with('#') && word.chars().all(|c| c.is_ascii_hexdigit());
            let unit = text[..at]
                .trim_end()
                .ends_with(|c: char| c.is_ascii_digit())
                && UNITS.contains(&word.to_lowercase().as_str());
            if colour || unit || self.kept(word) {
                out.push_str(word);
            } else {
                let n = self.tokens.len() + 1;
                let mark = self
                    .tokens
                    .entry(word.to_owned())
                    .or_insert_with(|| format!("‹t{n}›"));
                out.push_str(mark);
            }
        }
        out.push_str(&text[last..]);
        out
    }

    /// A message: only what it quotes is redacted, as [`Redact::text`].
    pub(crate) fn quoted(&mut self, text: &str) -> String {
        if !self.on {
            return text.to_owned();
        }
        let mut out = String::with_capacity(text.len());
        for (i, part) in text.split('"').enumerate() {
            if i > 0 {
                out.push('"');
            }
            if i % 2 == 1 {
                out.push_str(&self.text(part));
            } else {
                out.push_str(part);
            }
        }
        out
    }

    /// A cell of Tableau's rows: text that is not a date, a field's id (a Measure Names member)
    /// or one of the app's names becomes `‹mN›`.
    pub(crate) fn value(&mut self, value: &Value) -> String {
        match value {
            Value::Null => "null".into(),
            Value::String(s) => self.member(s),
            other => other.to_string(),
        }
    }

    /// A member of a field: kept when it is a date, a field's id or one of the app's names,
    /// else `‹mN›`.
    pub(crate) fn member(&mut self, s: &str) -> String {
        if !self.on || is_date(s) || is_field(s) || self.names.contains(&s.to_lowercase()) {
            return s.to_owned();
        }
        let n = self.members.len() + 1;
        self.members
            .entry(s.to_owned())
            .or_insert_with(|| format!("‹m{n}›"))
            .clone()
    }

    /// A Tableau literal (a parameter's value, a filter's member): a quoted string is redacted
    /// as [`Redact::member`], its quotes kept; a number, a `#date#`, a boolean or `%null%` is
    /// kept; any other text is a member.
    pub(crate) fn literal(&mut self, text: &str) -> String {
        let t = text.trim();
        for q in ['"', '\''] {
            if t.len() >= 2 && t.starts_with(q) && t.ends_with(q) {
                let inner = t[1..t.len() - 1].replace(&format!("{q}{q}"), &q.to_string());
                return format!("{q}{}{q}", self.member(&inner));
            }
        }
        let plain = t.parse::<f64>().is_ok()
            || (t.len() >= 2 && t.starts_with('#') && t.ends_with('#'))
            || matches!(t.to_lowercase().as_str(), "true" | "false" | "%null%" | "");
        if plain {
            text.to_owned()
        } else {
            self.member(t)
        }
    }

    /// A formula: field references, functions, operators and numbers are kept; each string
    /// literal is redacted as [`Redact::member`] and each comment's text replaced.
    pub(crate) fn formula(&mut self, text: &str) -> String {
        if !self.on {
            return text.to_owned();
        }
        let mut out = String::with_capacity(text.len());
        let mut chars = text.chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                '[' => {
                    out.push(c);
                    while let Some(d) = chars.next() {
                        out.push(d);
                        if d == ']' {
                            if chars.peek() == Some(&']') {
                                out.push(']');
                                chars.next();
                            } else {
                                break;
                            }
                        }
                    }
                }
                '"' | '\'' => {
                    let mut inner = String::new();
                    while let Some(d) = chars.next() {
                        if d == c {
                            if chars.peek() == Some(&c) {
                                inner.push(c);
                                chars.next();
                            } else {
                                break;
                            }
                        } else {
                            inner.push(d);
                        }
                    }
                    let member = self.member(&inner);
                    let escaped = member.replace(c, &format!("{c}{c}"));
                    let _ = write!(out, "{c}{escaped}{c}");
                }
                '/' if chars.peek() == Some(&'/') => {
                    out.push_str("// ‹comment›");
                    if chars.by_ref().any(|d| d == '\n') {
                        out.push('\n');
                    }
                }
                _ => out.push(c),
            }
        }
        out
    }

    fn kept(&self, word: &str) -> bool {
        if !word.chars().any(char::is_alphabetic) {
            return true;
        }
        let lower = word.to_lowercase();
        let digits = lower.trim_start_matches(|c: char| c.is_ascii_digit());
        if digits.len() < lower.len() && UNITS.contains(&digits) {
            return true;
        }
        if let Some((a, b)) = lower.split_once('t')
            && !a.is_empty()
            && !b.is_empty()
            && a.chars().chain(b.chars()).all(|c| c.is_ascii_digit())
        {
            return true;
        }
        self.keep.contains(&lower)
    }
}

/// Whether `s` is Tableau's id of a field (`[datasource].[name]`), as Measure Names members are.
fn is_field(s: &str) -> bool {
    s.starts_with('[') && s.ends_with(']') && s.contains("].[")
}

/// The words of `text` with their byte offsets: runs of letters, digits, `_` and `'`.
fn words(text: &str) -> impl Iterator<Item = (usize, &str)> {
    let is_word = |c: char| c.is_alphanumeric() || c == '_' || c == '\'';
    let mut rest = text.char_indices().peekable();
    std::iter::from_fn(move || {
        let (start, _) = loop {
            let (i, c) = rest.next()?;
            if is_word(c) {
                break (i, c);
            }
        };
        let mut end = text.len();
        while let Some(&(i, c)) = rest.peek() {
            if !is_word(c) {
                end = i;
                break;
            }
            rest.next();
        }
        let word = text[start..end].trim_end_matches('\'');
        Some((start, word))
    })
}

fn is_date(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() >= 10
        && b[..4].iter().all(u8::is_ascii_digit)
        && b[4] == b'-'
        && b[5..7].iter().all(u8::is_ascii_digit)
        && b[7] == b'-'
        && b[8..10].iter().all(u8::is_ascii_digit)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redaction_keeps_the_gates_words_numbers_colours_dates_and_the_apps_names() {
        let mut r = Redact::new(true, None);
        assert_eq!(
            r.text("zone 2: mark colour missing from the app"),
            "zone 2: mark colour missing from the app"
        );
        assert_eq!(
            r.text("#e3f0f8 (89.2 %) against 12.5 px, 600K, ΔE 8.5"),
            "#e3f0f8 (89.2 %) against 12.5 px, 600K, ΔE 8.5"
        );
        assert_eq!(
            r.text("Name:\t \tBetter Place, Better Days"),
            "‹t1›:\t \t‹t2› ‹t3›, ‹t2› ‹t4›"
        );
        assert_eq!(
            r.quoted("blocked: \"North\" and North"),
            "blocked: \"‹t5›\" and North"
        );
        assert_eq!(r.value(&Value::String("East".into())), "‹m1›");
        assert_eq!(
            r.value(&Value::String("2024-01-01T00:00:00".into())),
            "2024-01-01T00:00:00"
        );
        assert_eq!(r.value(&Value::String("East".into())), "‹m1›");
        assert_eq!(r.value(&serde_json::json!(52000)), "52000");
        let mut off = Redact::new(false, None);
        assert_eq!(off.text("Better Place"), "Better Place");
    }

    #[test]
    fn redaction_of_a_formula_or_literal_replaces_its_strings_and_comments_only() {
        let mut r = Redact::new(true, None);
        assert_eq!(
            r.formula("IF [Zone]] A] = \"East\" THEN 'it''s' END // the East rule\n+ 1"),
            "IF [Zone]] A] = \"‹m1›\" THEN '‹m2›' END // ‹comment›\n+ 1"
        );
        assert_eq!(r.literal("\"East\""), "\"‹m1›\"");
        assert_eq!(r.literal("North"), "‹m3›");
        for kept in ["2023", "-1.5", "#2024-01-01#", "true", "%null%"] {
            assert_eq!(r.literal(kept), kept);
        }
        let mut off = Redact::new(false, None);
        assert_eq!(off.formula("[A] = \"East\""), "[A] = \"East\"");
        assert_eq!(off.literal("\"East\""), "\"East\"");
    }

    #[test]
    fn a_blocker_pages_row_is_read_by_its_anchor() {
        let (what, todo) = page_row("filterMember").expect("the row");
        assert!(what.starts_with("A filter member"), "{what}");
        assert!(todo.starts_with("by hand: write the member"), "{todo}");
        assert!(page_row("omission-legend").is_some());
        assert_eq!(page_row("noSuchConstruct"), None);
    }
}
