//! Offline planning of the sample corpus with a synthetic name map. Asserts counts and outcomes
//! only: nothing derived from a corpus workbook is written to any committed file; details go to
//! stderr when a check fails.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test helpers may panic"
)]

use std::collections::BTreeMap;

use rfm_plan::{Experiments, NameMap, PlanOptions, plan, template};

/// Stack size for resolving: formulas nest deeply in some workbooks.
const STACK_BYTES: usize = 16 << 20;

/// Per sample: visible worksheets planned, and blocked. A worksheet published as a tab of its own
/// is visible: crunch and seattle each show such worksheets outside their dashboards.
fn expected(id: &str) -> (usize, usize) {
    match id {
        "lod" => (3, 0),
        "crunch" => (2, 3),
        "drill" => (17, 6),
        // The last worksheet has three panes at their own grains and a top-N filter ranked by
        // a value that reads a parameter. The ranking is computed once and every pane takes
        // its members, as Tableau does: it passes G1 in every captured scenario.
        "hr" => (35, 0),
        "kpi" => (27, 0),
        "seattle" => (11, 0),
        // One worksheet concatenates a continuous date part with a measure on one shelf. Each
        // pane is planned at its own grain: the measure's pane leaves the date part out of its
        // level of detail, as Tableau does, and holds it null on its rows. It is not judged by
        // G1 (the sample's views are in a story).
        "twoeras" => (7, 1),
        "window" => (4, 0),
        _ => (usize::MAX, usize::MAX),
    }
}

fn run_corpus() {
    let mut failures = Vec::new();
    let mut workbooks = 0;
    for (id, path) in rfm_testkit::corpus::all() {
        workbooks += 1;
        let loaded = rfm_pipeline::load(&path).unwrap();
        let names = NameMap::synthetic(&loaded.workbook);
        let planning = plan(&loaded.resolution.model, &names, &PlanOptions::default());
        let again = plan(&loaded.resolution.model, &names, &PlanOptions::default());
        if serde_json::to_string(&planning.plan).unwrap()
            != serde_json::to_string(&again.plan).unwrap()
        {
            failures.push(format!("{id}: the plan differs between two runs"));
        }
        // Modules change no saved plan: every worksheet is as planned without them.
        let without = rfm_plan::plan_without_modules(
            &loaded.resolution.model,
            &names,
            &PlanOptions::default(),
            &Experiments::default(),
        );
        let strip = |plan: &rfm_ir::plan::DataPlan| {
            let sheets: Vec<_> = plan
                .worksheets
                .iter()
                .cloned()
                .map(|mut w| {
                    w.module = None;
                    for control in &mut w.controls {
                        control.module = None;
                    }
                    w
                })
                .collect();
            serde_json::to_string(&sheets).unwrap()
        };
        if strip(&without.plan) != strip(&planning.plan)
            || serde_json::to_string(&without.diagnostics).unwrap()
                != serde_json::to_string(&planning.diagnostics).unwrap()
        {
            failures.push(format!("{id}: modules change a saved plan"));
        }
        let report = rfm_pipeline::plan_report(&loaded.file_name, &planning.plan);
        if report.modules_complete + report.modules_partial != report.planned {
            failures.push(format!("{id}: a planned worksheet has no module"));
        }
        let got = (report.planned, report.blocked);
        if got != expected(&id) {
            let mut constructs: BTreeMap<&str, usize> = BTreeMap::new();
            for sheet in &report.worksheets {
                for blocker in &sheet.blockers {
                    *constructs.entry(blocker.construct.as_str()).or_default() += 1;
                }
            }
            failures.push(format!(
                "{id}: planned and blocked {got:?}, expected {:?}; constructs {constructs:?}",
                expected(&id)
            ));
        }
        for sheet in &planning.plan.worksheets {
            match &sheet.query {
                Some(query) => {
                    let text = match rfm_plan::dax::query(query) {
                        Ok(text) => text,
                        Err(e) => {
                            failures.push(format!("{id}: a planned worksheet has no DAX: {e}"));
                            continue;
                        }
                    };
                    let inputs = &planning.plan.inputs;
                    let rendered = sheet.module.as_ref().map(|m| {
                        template::state_of(&loaded.resolution.model, inputs, m).and_then(|state| {
                            template::render(inputs, m, &state).map_err(|e| e.to_string())
                        })
                    });
                    match rendered {
                        Some(Ok(template::Rendering::Query(r))) if r == text => {}
                        Some(Ok(_)) => failures.push(format!(
                            "{id}: a module rendered in the saved state is not the emitted query"
                        )),
                        Some(Err(e)) => failures.push(format!(
                            "{id}: a module does not render in the saved state: {e}"
                        )),
                        None => failures.push(format!("{id}: a planned worksheet has no module")),
                    }
                }
                None if sheet.blockers.is_empty() => {
                    failures.push(format!("{id}: a worksheet is neither planned nor blocked"));
                }
                None if !sheet.parameters.is_empty() => {
                    failures.push(format!(
                        "{id}: a blocked worksheet records parameter effects"
                    ));
                }
                None => {}
            }
            for blocker in &sheet.blockers {
                match rfm_plan::blockers::lookup(&blocker.construct) {
                    Some(entry) if entry.codes.contains(&blocker.code) => {}
                    Some(_) => failures.push(format!(
                        "{id}: {} carries {}, which its registry entry does not list",
                        blocker.construct, blocker.code
                    )),
                    None => failures.push(format!(
                        "{id}: {} is not in the blocker registry",
                        blocker.construct
                    )),
                }
            }
        }
        let conformance = template::conformance(
            &loaded.resolution.model,
            &names,
            (&PlanOptions::default(), &Experiments::default()),
            &planning.plan,
            &[],
        );
        // In the samples, no module's states are past the bounds: only the size limit's state
        // is left out where an earlier worksheet checked it.
        for excess in &conformance.excess {
            if !excess.reason.starts_with("the filter size limit") {
                failures.push(format!(
                    "{id}: {} states of {} left out: {}",
                    excess.states, excess.worksheet, excess.reason
                ));
            }
        }
        let cases = conformance.cases;
        let disagree = cases.iter().filter(|c| !c.agrees()).count();
        if disagree > 0 {
            failures.push(format!(
                "{id}: {disagree} of {} conformance states render other than the planner",
                cases.len()
            ));
        }
        if planning.plan.fused.iter().any(|f| f.module.is_none()) {
            failures.push(format!("{id}: a fused query has no module"));
        }
        let (fused, fused_excess) = template::fused_conformance(
            &loaded.resolution.model,
            &names,
            (&PlanOptions::default(), &Experiments::default()),
            &planning.plan,
            &[],
        );
        let disagree = fused.iter().filter(|c| !c.agrees()).count();
        if disagree > 0 {
            failures.push(format!(
                "{id}: {disagree} of {} fused conformance states render other than the planner",
                fused.len()
            ));
        }
        let (requests, request_excess) = rfm_plan::requests::request_conformance(
            &loaded.resolution.model,
            &names,
            (&PlanOptions::default(), &Experiments::default()),
            &planning.plan,
            &[],
        );
        let disagree = requests.iter().filter(|c| !c.agrees()).count();
        if disagree > 0 {
            failures.push(format!(
                "{id}: {disagree} of {} request conformance states render other than the planner",
                requests.len()
            ));
        }
        // Nor any fused query's or request's, but for the size limit's.
        for excess in fused_excess.iter().chain(&request_excess) {
            if !excess.reason.starts_with("the filter size limit") {
                failures.push(format!(
                    "{id}: {} states of {} left out: {}",
                    excess.states, excess.name, excess.reason
                ));
            }
        }
        // Every control with a domain query has a domain module that never reads its own input
        // and agrees with the planner in every state its worksheet is checked in.
        for sheet in &planning.plan.worksheets {
            for control in &sheet.controls {
                match (&control.query, &control.module, &sheet.module) {
                    (Some(_), None, Some(_)) => failures.push(format!(
                        "{id}: a control of {} has a domain query and no module",
                        sheet.name
                    )),
                    (_, Some(module), _)
                        if control
                            .input
                            .as_ref()
                            .is_some_and(|own| module.inputs.iter().any(|i| &i.input == own)) =>
                    {
                        failures.push(format!(
                            "{id}: a domain module of {} reads its own input",
                            sheet.name
                        ));
                    }
                    _ => {}
                }
            }
        }
        let domains = rfm_plan::domains::conformance(
            &loaded.resolution.model,
            &names,
            (&PlanOptions::default(), &Experiments::default()),
            &planning.plan,
        );
        let disagree = domains.iter().filter(|c| !c.agrees()).count();
        eprintln!("{id}: {} domain states, {disagree} disagree", domains.len());
        if disagree > 0 {
            failures.push(format!(
                "{id}: {disagree} of {} domain states render other than the planner",
                domains.len()
            ));
        }
        for design in &planning.plan.designs {
            if let Err(e) = rfm_plan::sql::derive_sql(design) {
                failures.push(format!("{id}: a design has no SQL: {e}"));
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
    for failure in &failures {
        eprintln!("{failure}");
    }
    assert!(
        failures.is_empty(),
        "{} corpus checks failed",
        failures.len()
    );
}

#[test]
fn corpus_plans_with_expected_counts() {
    std::thread::Builder::new()
        .stack_size(STACK_BYTES)
        .spawn(run_corpus)
        .unwrap()
        .join()
        .unwrap();
}

/// crunch on a staged copy whose statistics count every text column, with values that differ
/// only in case in `variants` (by Delta name) and in none other.
fn crunch_staged(
    loaded: &rfm_pipeline::Loaded,
    variants: &std::collections::BTreeSet<String>,
) -> rfm_ir::plan::DataPlan {
    let mut names = NameMap::synthetic(&loaded.workbook).on_staged_copy("compute the statistics");
    for source in names.sources.values_mut() {
        for field in source.fields.values_mut() {
            if field.delta_type == "string" {
                let folded = if variants.contains(&field.delta_name) {
                    99
                } else {
                    100
                };
                field.distinct_count = Some(100);
                field.case_folded_distinct_count = Some(folded);
                field.non_ascii_count = Some(0);
                field.trailing_space_count = Some(0);
                field.null_count = Some(0);
            }
        }
    }
    plan(&loaded.resolution.model, &names, &PlanOptions::default()).plan
}

fn run_crunch_filter_only() {
    let Some(path) = rfm_testkit::corpus::workbook("crunch") else {
        assert!(
            !rfm_testkit::corpus::is_required(),
            "the corpus is required but absent: run `cargo xtask corpus fetch`"
        );
        eprintln!("corpus absent; skipped");
        return;
    };
    let loaded = rfm_pipeline::load(&path).unwrap();
    let none = std::collections::BTreeSet::new();
    let base = crunch_staged(&loaded, &none);
    let planned = |plan: &rfm_ir::plan::DataPlan| -> Vec<String> {
        plan.worksheets
            .iter()
            .filter(|w| w.query.is_some() && w.blockers.is_empty())
            .map(|w| w.name.clone())
            .collect()
    };
    // The Delta name of the text column a model column copies.
    let copied = |table: &str, column: &str| -> Option<String> {
        base.designs
            .iter()
            .flat_map(|d| &d.tables)
            .filter(|t| t.name == table)
            .flat_map(|t| &t.columns)
            .find(|c| c.name == column && c.value_type == rfm_ir::plan::ScalarType::String)
            .and_then(|c| match &c.definition {
                rfm_ir::plan::ColumnDefinition::Copy { column } => Some(column.clone()),
                _ => None,
            })
    };
    let mut filtered = std::collections::BTreeSet::new();
    let mut shown = std::collections::BTreeSet::new();
    for sheet in base.worksheets.iter().filter(|w| w.blockers.is_empty()) {
        let Some(query) = &sheet.query else { continue };
        for filter in &query.filters {
            filtered.extend(copied(&filter.column.table, &filter.column.column));
        }
        for column in &query.result {
            if let rfm_ir::plan::ResultSource::GroupBy { column } = &column.source {
                shown.extend(copied(&column.table, &column.column));
            }
        }
    }
    let only_filtered: std::collections::BTreeSet<String> =
        filtered.difference(&shown).cloned().collect();
    assert!(
        !planned(&base).is_empty() && !only_filtered.is_empty() && !shown.is_empty(),
        "crunch: {} planned, {} text columns only filtered, {} shown",
        planned(&base).len(),
        only_filtered.len(),
        shown.len()
    );
    // Variants in the columns its worksheets only filter on: every one still plans.
    assert_eq!(
        planned(&crunch_staged(&loaded, &only_filtered)),
        planned(&base),
        "crunch: a worksheet that only filters on a column with case variants is refused"
    );
    // Variants in the columns they show: the rule is live on this copy.
    let refused = crunch_staged(&loaded, &shown);
    assert!(
        refused
            .worksheets
            .iter()
            .any(|w| w.blockers.iter().any(|b| b.construct == "caseVariants")),
        "crunch: no worksheet showing a column with case variants is refused"
    );
}

#[test]
fn crunch_plans_its_worksheets_that_only_filter_on_a_column_with_case_variants() {
    std::thread::Builder::new()
        .stack_size(STACK_BYTES)
        .spawn(run_crunch_filter_only)
        .unwrap()
        .join()
        .unwrap();
}
