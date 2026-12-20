#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test helpers may panic"
)]
//! The conformance workbook (`rfm_testkit::conformance`, committed in `corpus/conformance/`):
//! the committed files are what the generator writes; our own pipeline reads it, and every
//! worksheet plans or blocks by the construct it is expected to; every probe of a planned
//! worksheet exercises the function-table row it claims to verify; and every row of the
//! function table not yet verified against Tableau has a probe, or is listed here with the
//! reason it has none.

use std::collections::BTreeSet;
use std::io::Cursor;
use std::sync::OnceLock;

use rfm_ir::plan::{
    ColumnDefinition, DataPlan, FrameBound, QueryPlan, TableCalcPlan, TypedExpr, WindowFrame,
    WorksheetPlan,
};
use rfm_plan::functions::{MAPPINGS, rows};
use rfm_plan::{Clock, NameMap, PlanOptions, Planning, plan};
use rfm_tableau::{Limits, extract, read};
use rfm_testkit::conformance::{self, Form, Format, SHEETS, siblings};

/// Rows of the function table with no probe: the reason each has none.
const UNPROBED: &[(&str, &str)] = &[
    (
        "DATEPART (my)",
        "A workbook instance, not a Tableau calculation form. Offline shelf and emitter tests \
         exercise it; execution against Tableau remains to be checked.",
    ),
    (
        "MAKEDATETIME (time part)",
        "A date part on a shelf of a calculation, not a calculation form a probe can hold. \
         Offline shelf tests exercise it; the hour is judged against one census workbook's \
         capture through G1; the minute and second remain to be checked.",
    ),
    (
        "TABLECALC PREVIOUS_VALUE",
        "Planned as a first-row window plus a running sum, whose own rows are probed. Offline \
         view tests exercise the form; the recurrence is checked against captured marks and \
         judged through G1 on census workbooks.",
    ),
];

fn planning() -> &'static Planning {
    static PLANNING: OnceLock<Planning> = OnceLock::new();
    PLANNING.get_or_init(|| {
        let xml = conformance::workbook_xml();
        let raw = read(
            Cursor::new(xml.as_bytes()),
            conformance::WORKBOOK,
            &Limits::default(),
        )
        .expect("the conformance workbook reads");
        let workbook = extract(&raw)
            .expect("the conformance workbook extracts")
            .workbook;
        let resolution = rfm_resolve::resolve(&workbook);
        let names = NameMap::synthetic(&workbook);
        plan(
            &resolution.model,
            &names,
            &PlanOptions {
                clock: Clock::parse_rfc3339("2026-01-15T12:00:00Z"),
                ..PlanOptions::default()
            },
        )
    })
}

fn sheet_plan<'a>(plan: &'a DataPlan, name: &str) -> &'a WorksheetPlan {
    plan.worksheets
        .iter()
        .find(|w| w.name == name)
        .unwrap_or_else(|| panic!("no plan for worksheet {name}"))
}

fn keys_of(expr: &TypedExpr, out: &mut BTreeSet<&'static str>) {
    out.extend(rows(expr));
}

/// The row a table calculation exercises: the planner writes `RUNNING_AVG`, `_COUNT`, `_MIN`
/// and `_MAX` as the window function over the frame from the first row to the current one.
fn table_calc_key(t: &TableCalcPlan) -> Option<&'static str> {
    let function = serde_json::to_value(t.function).ok()?;
    let name = function.as_str()?.to_ascii_uppercase();
    let running = matches!(
        &t.frame,
        Some(WindowFrame {
            start: FrameBound::First,
            end: FrameBound::Current { offset: 0 }
        })
    );
    let name = match name.strip_prefix("WINDOW") {
        Some(rest) if running => format!("RUNNING{rest}"),
        _ => name,
    };
    MAPPINGS
        .iter()
        .find(|m| {
            m.key
                .strip_prefix("TABLECALC ")
                .is_some_and(|k| k.replace('_', "") == name)
        })
        .map(|m| m.key)
}

/// The function-table rows a planned worksheet exercises: its measures, computed dimensions,
/// table calculations and the derived model columns its query reads; `CLOCK` when it reads
/// the clock; `TABLECALC TOTAL` for a total over the partition (a level-of-detail value named
/// `<measure> (total)`).
fn exercised(plan: &DataPlan, w: &WorksheetPlan, query: &QueryPlan) -> BTreeSet<&'static str> {
    let mut out = BTreeSet::new();
    for m in &query.measures {
        keys_of(&m.expr, &mut out);
    }
    for d in &query.computed_dimensions {
        keys_of(&d.expr, &mut out);
    }
    for t in &query.table_calcs {
        out.extend(table_calc_key(t));
        if let Some(expr) = &t.expr {
            keys_of(expr, &mut out);
        }
    }
    if query.lods.iter().any(|l| l.name.ends_with(" (total)")) {
        out.insert("TABLECALC TOTAL");
    }
    if w.parameters
        .iter()
        .any(|p| p.parameter.as_str().starts_with("clock:"))
    {
        out.insert("CLOCK");
    }
    let text = serde_json::to_string(query).unwrap();
    for design in &plan.designs {
        for table in &design.tables {
            for column in &table.columns {
                if let ColumnDefinition::Derived { expr } = &column.definition
                    && text.contains(&format!("\"{}\"", column.name))
                {
                    keys_of(expr, &mut out);
                }
            }
        }
    }
    out
}

/// Rows the planner rewrites into other rows, so no node of the plan carries their key: the
/// evidence is that the probe's own measure is planned.
const LOWERED: &[&str] = &["CORR", "COVAR", "COVARP"];
#[test]
fn the_committed_files_are_what_the_generator_writes() {
    let dir = rfm_testkit::workspace_root()
        .join("corpus")
        .join("conformance");
    for (name, contents) in conformance::files() {
        let committed = std::fs::read_to_string(dir.join(name))
            .unwrap_or_else(|e| panic!("corpus/conformance/{name}: {e}"))
            .replace("\r\n", "\n");
        assert!(
            committed == contents,
            "corpus/conformance/{name} is stale: run `cargo xtask conformance write`"
        );
    }
}

#[test]
fn every_worksheet_plans_or_blocks_as_expected() {
    let plan = &planning().plan;
    let mut wrong = Vec::new();
    for sheet in SHEETS {
        let w = sheet_plan(plan, sheet.name);
        let got: BTreeSet<&str> = w.blockers.iter().map(|b| b.construct.as_str()).collect();
        let expected: BTreeSet<&str> = sheet.blocks.iter().copied().collect();
        if got != expected || w.query.is_some() != sheet.blocks.is_empty() {
            let detail: Vec<String> = w
                .blockers
                .iter()
                .map(|b| format!("{}: {}", b.construct, b.message))
                .collect();
            wrong.push(format!(
                "{} (query: {}): {detail:#?}",
                sheet.name,
                w.query.is_some()
            ));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn every_probe_exercises_its_row() {
    let plan = &planning().plan;
    let mut missing = Vec::new();
    for sheet in SHEETS.iter().filter(|s| s.blocks.is_empty()) {
        let w = sheet_plan(plan, sheet.name);
        let Some(query) = &w.query else { continue };
        let keys = exercised(plan, w, query);
        if sheet.form == Form::TableCalcs {
            for t in &query.table_calcs {
                if t.order_by.is_empty() {
                    missing.push(format!("{} / {}: addresses nothing", sheet.name, t.name));
                }
            }
        }
        for probe in conformance::probes(sheet) {
            let lowered = LOWERED.contains(&probe.key)
                && query.measures.iter().any(|m| {
                    m.instance
                        .as_str()
                        .contains(&conformance::calc_name(&probe, sheet.form))
                });
            if !probe.key.is_empty() && !keys.contains(probe.key) && !lowered {
                missing.push(format!(
                    "{} / {} ({:?}): {} not in {keys:?}",
                    sheet.name, probe.name, sheet.form, probe.key
                ));
            }
        }
    }
    assert!(missing.is_empty(), "{}", missing.join("\n"));
}

#[test]
fn every_unverified_row_has_a_probe() {
    let probed: BTreeSet<&str> = SHEETS
        .iter()
        .filter(|s| s.blocks.is_empty())
        .flat_map(|s| conformance::probes(s).into_iter().map(|p| p.key))
        .collect();
    for probe in SHEETS.iter().flat_map(|s| s.probes.iter()) {
        assert!(
            probe.key.is_empty() || MAPPINGS.iter().any(|m| m.key == probe.key),
            "{}: {} is not a row of the function table",
            probe.name,
            probe.key
        );
    }
    let unprobed: Vec<&str> = MAPPINGS
        .iter()
        .filter(|m| m.semantics.contains("Not verified against Tableau"))
        .map(|m| m.key)
        .filter(|k| !probed.contains(k) && !UNPROBED.iter().any(|(u, _)| u == k))
        .collect();
    assert!(
        unprobed.is_empty(),
        "unverified rows with no probe: {unprobed:?}"
    );
}

/// Every format guess flipped to the value to try next still gives workbooks our own reader
/// and extractor accept, so a rebuild after a refused publish can be checked before it is
/// published again.
#[test]
fn every_flipped_guess_still_reads() {
    for option in conformance::OPTIONS {
        let mut format = Format::default();
        format.set(option.name, None).unwrap();
        let workbooks = std::iter::once((
            conformance::WORKBOOK,
            conformance::workbook_xml_with(&format),
        ))
        .chain(
            siblings::SIBLINGS
                .iter()
                .map(|s| (s.workbook, siblings::workbook_xml(s, &format))),
        );
        for (name, xml) in workbooks {
            let raw = read(Cursor::new(xml.as_bytes()), name, &Limits::default())
                .unwrap_or_else(|e| panic!("{name} with {}: {e}", option.name));
            extract(&raw).unwrap_or_else(|e| panic!("{name} with {}: {e}", option.name));
        }
    }
}

fn plan_of(workbook: &str, xml: &str) -> DataPlan {
    let raw = read(Cursor::new(xml.as_bytes()), workbook, &Limits::default())
        .unwrap_or_else(|e| panic!("{workbook} reads: {e}"));
    let workbook = extract(&raw)
        .unwrap_or_else(|e| panic!("{workbook} extracts: {e}"))
        .workbook;
    let resolution = rfm_resolve::resolve(&workbook);
    let names = NameMap::synthetic(&workbook);
    plan(
        &resolution.model,
        &names,
        &PlanOptions {
            clock: Clock::parse_rfc3339("2026-01-15T12:00:00Z"),
            ..PlanOptions::default()
        },
    )
    .plan
}

/// The sibling workbooks (relationships, layers, filters) are read by our own pipeline and each
/// worksheet plans, or blocks by exactly the constructs its specification says it does today.
#[test]
fn every_sibling_worksheet_plans_or_blocks_as_expected() {
    let mut wrong = Vec::new();
    for sibling in siblings::SIBLINGS {
        let xml = siblings::workbook_xml(sibling, &Format::default());
        let plan = plan_of(sibling.workbook, &xml);
        assert_eq!(
            plan.worksheets.len(),
            sibling.sheets.len(),
            "{}",
            sibling.workbook
        );
        for sheet in sibling.sheets {
            let w = sheet_plan(&plan, sheet.name);
            let got: BTreeSet<&str> = w.blockers.iter().map(|b| b.construct.as_str()).collect();
            let expected: BTreeSet<&str> = sheet.blocks.iter().copied().collect();
            if got != expected || w.query.is_some() != sheet.blocks.is_empty() {
                let detail: Vec<String> = w
                    .blockers
                    .iter()
                    .map(|b| format!("{}: {}", b.construct, b.message))
                    .collect();
                wrong.push(format!(
                    "{} / {} (query: {}): {detail:#?}",
                    sibling.workbook,
                    sheet.name,
                    w.query.is_some()
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
