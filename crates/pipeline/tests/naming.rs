//! The names of model columns and query measures do not depend on which other worksheets plan
//! (`docs/spikes/data-model.md`, "Names of shared derived columns"). Each planned worksheet of
//! each sample is planned alone, with every other worksheet hidden: its query text, and the name
//! of every model column it reads, must be what the whole workbook's plan gives it; and the
//! whole workbook planned with its worksheets in reverse order gives every column and every
//! query the same text. Asserts
//! counts only; details go to stderr when a check fails.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test helpers may panic"
)]

use std::collections::BTreeMap;

use rfm_ir::plan::{ColumnDefinition, DataPlan};
use rfm_plan::{NameMap, PlanOptions, plan};

/// Stack size for resolving: formulas nest deeply in some workbooks.
const STACK_BYTES: usize = 16 << 20;

/// Every model column of a plan: (data source, table, definition) → (model name, Delta name).
fn columns(plan: &DataPlan) -> BTreeMap<String, (String, String)> {
    let mut out = BTreeMap::new();
    for design in &plan.designs {
        for table in &design.tables {
            for column in &table.columns {
                let key = format!(
                    "{}|{}|{}",
                    design.datasource,
                    table.name,
                    definition_key(&column.definition)
                );
                out.insert(key, (column.name.clone(), column.delta_name.clone()));
            }
        }
    }
    out
}

fn definition_key(definition: &ColumnDefinition) -> String {
    serde_json::to_string(definition).unwrap()
}

fn run() {
    let mut failures = Vec::new();
    let mut workbooks = 0;
    let mut checked = 0;
    // `RFM_NAMING_ONLY=drill,kpi` checks only those samples, when diagnosing.
    let only: Option<Vec<String>> = std::env::var("RFM_NAMING_ONLY")
        .ok()
        .map(|v| v.split(',').map(str::to_owned).collect());
    for (id, path) in rfm_testkit::corpus::all() {
        if only.as_ref().is_some_and(|o| !o.contains(&id)) {
            continue;
        }
        workbooks += 1;
        let loaded = rfm_pipeline::load(&path).unwrap();
        let names = NameMap::synthetic(&loaded.workbook);
        let model = &loaded.resolution.model;
        rfm_plan::work::reset();
        let whole = plan(model, &names, &PlanOptions::default());
        let decided = rfm_plan::work::get().namings;
        let whole_columns = columns(&whole.plan);

        // A field is lowered for names once per data source and settings (once per state when it
        // reads a parameter) in a planning pass, not once per worksheet: a workbook with every
        // worksheet twice lowers no more of them.
        let mut doubled = model.clone();
        let copies: Vec<_> = doubled
            .worksheets
            .iter()
            .map(|ws| {
                let mut copy = ws.clone();
                copy.id = format!("{}copy", ws.id).parse().unwrap();
                copy.name = format!("{} (copy)", ws.name);
                copy
            })
            .collect();
        doubled.worksheets.extend(copies);
        rfm_plan::work::reset();
        let _ = plan(&doubled, &names, &PlanOptions::default());
        let twice = rfm_plan::work::get().namings;
        if twice > decided {
            failures.push(format!(
                "{id}: fields lowered for names {decided} times for the workbook, {twice} for it doubled"
            ));
        }
        let text = |w: &rfm_ir::plan::WorksheetPlan| {
            w.query.as_ref().map(|q| rfm_plan::dax::query(q).unwrap())
        };

        // The workbook planned with its worksheets in reverse order names every column and
        // writes every query as in the saved order.
        let mut reversed = model.clone();
        reversed.worksheets.reverse();
        let backwards = plan(&reversed, &names, &PlanOptions::default());
        if columns(&backwards.plan) != whole_columns {
            failures.push(format!("{id}: the columns differ in reverse order"));
        }
        for sheet in &whole.plan.worksheets {
            let other = backwards
                .plan
                .worksheets
                .iter()
                .find(|w| w.worksheet == sheet.worksheet);
            if other.map(text) != Some(text(sheet)) {
                failures.push(format!(
                    "{id}: {}: the query text differs in reverse order",
                    sheet.name
                ));
            }
        }

        for sheet in whole.plan.worksheets.iter().filter(|w| w.query.is_some()) {
            let mut alone = model.clone();
            for ws in &mut alone.worksheets {
                if ws.id != sheet.worksheet {
                    ws.visibility.visible = false;
                }
            }
            let solo = plan(&alone, &names, &PlanOptions::default());
            let Some(solo_sheet) = solo
                .plan
                .worksheets
                .iter()
                .find(|w| w.worksheet == sheet.worksheet)
            else {
                failures.push(format!("{id}: {} is not planned alone", sheet.name));
                continue;
            };
            checked += 1;
            for (key, name) in columns(&solo.plan) {
                match whole_columns.get(&key) {
                    Some(n) if *n == name => {}
                    Some(n) => failures.push(format!(
                        "{id}: {}: a column is {name:?} alone and {n:?} in the workbook: {}",
                        sheet.name,
                        key.chars().take(400).collect::<String>()
                    )),
                    None => failures.push(format!(
                        "{id}: {}: a column {name:?} alone is not in the workbook's design",
                        sheet.name
                    )),
                }
            }
            if text(solo_sheet) != text(sheet) {
                failures.push(format!(
                    "{id}: {}: the query text differs when planned alone",
                    sheet.name
                ));
            }
        }
    }
    if workbooks == 0 {
        assert!(
            !rfm_testkit::corpus::is_required(),
            "the corpus is required but absent: run `cargo xtask corpus fetch`"
        );
        eprintln!("corpus absent; skipped");
        return;
    }
    eprintln!("{checked} worksheets planned alone");
    for failure in &failures {
        eprintln!("{failure}");
    }
    assert!(
        failures.is_empty(),
        "{} naming checks failed",
        failures.len()
    );
}

#[test]
fn a_worksheet_planned_alone_reads_the_same_names() {
    std::thread::Builder::new()
        .stack_size(STACK_BYTES)
        .spawn(run)
        .unwrap()
        .join()
        .unwrap();
}

/// A plan and the checks of its modules, fused queries and requests made under
/// [`rfm_plan::sharing_names`] give what each gives made alone, lowering fields for names once
/// rather than once per call: on the KPI sample, half as many lowerings (552 alone, 276
/// shared). `migrate plan --out` and a run plan and check each workbook this way.
#[test]
fn a_plan_and_its_checks_share_what_naming_lowered() {
    let Some(path) = rfm_testkit::corpus::workbook("kpi") else {
        return;
    };
    let loaded = rfm_pipeline::load(&path).unwrap();
    let names = NameMap::synthetic(&loaded.workbook);
    let model = &loaded.resolution.model;
    let rules = (&PlanOptions::default(), &rfm_plan::Experiments::default());
    let checked = || {
        let planning = rfm_plan::plan_with(model, &names, rules.0, rules.1);
        let modules = rfm_plan::template::conformance(model, &names, rules, &planning.plan, &[]);
        let requests = rfm_plan::requests::app_requests(&planning.plan);
        let fused =
            rfm_plan::requests::fused_and_request_conformance(model, &names, rules, &requests, &[]);
        (planning.plan, modules, fused)
    };
    rfm_plan::work::reset();
    let alone = checked();
    let lowered_alone = rfm_plan::work::get().namings;
    rfm_plan::work::reset();
    let shared = rfm_plan::sharing_names(checked);
    let lowered_shared = rfm_plan::work::get().namings;
    assert!(shared == alone, "names differ when shared");
    assert!(
        lowered_shared < lowered_alone,
        "{lowered_shared} lowerings for names shared, {lowered_alone} alone"
    );
}
