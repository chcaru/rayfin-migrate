//! Resolution of the sample corpus. Asserts counts and invariants only: nothing derived from a
//! corpus workbook is written to any committed file; details go to stderr when a check fails.
//!
//! The corpus-wide numbers are compared with the census of `docs/evidence.md` (regular-expression
//! scripts over the XML). Where the resolver's number differs, the comment next to it says why.
//! The census counts only calculated fields declared on data sources; the resolver also catalogs
//! the "local" calculations Tableau declares only in a worksheet's dependency block (ad-hoc
//! calculations typed on a shelf), which the comparable numbers below leave out.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test helpers may panic"
)]

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use rfm_ir::semantic::{CalcLevel, CalcStatus, InstanceDerivation, Place, SemanticModel, ViewRole};
use rfm_ir::workbook::Role;
use rfm_resolve::{Resolution, resolve};
use rfm_tableau::{ExtractOptions, Limits, content_sha256, extract_with, open};

/// Stack size for resolving and serializing: formulas nest deeply in some workbooks.
const STACK_BYTES: usize = 16 << 20;

/// Diagnostics each workbook is expected to produce, by code. Every one is a genuine defect of
/// the sample:
/// - twoeras: a formula (in an unreachable calc) opens a string literal it never closes, which
///   Tableau rejects too (`RES0001`);
/// - kpi: a tooltip names an instance of a calculation that no longer exists anywhere in the
///   workbook (`RES0201`);
/// - drill: action-filter, inclusion and exclusion groups name levels whose fields were deleted
///   from the data source (`RES0201` ×9), and a filter names the implicit action of a viz in
///   tooltip, which is not stored as an action (`RES0303`).
fn expected_diagnostics(id: &str) -> BTreeMap<&'static str, usize> {
    match id {
        "twoeras" => BTreeMap::from([("RES0001", 1)]),
        "kpi" => BTreeMap::from([("RES0201", 1)]),
        "drill" => BTreeMap::from([("RES0201", 9), ("RES0303", 1)]),
        _ => BTreeMap::new(),
    }
}

fn resolve_file(path: &Path) -> Resolution {
    let raw = open(path).unwrap();
    let file = std::fs::File::open(path).unwrap();
    let digest = content_sha256(
        std::io::BufReader::new(file),
        &raw.source.file_name,
        &Limits::default(),
    )
    .unwrap();
    let options = ExtractOptions {
        content_sha256: Some(digest),
        ..ExtractOptions::default()
    };
    resolve(&extract_with(&raw, &options).unwrap().workbook)
}

/// Corpus-wide counts comparable with the census.
#[derive(Debug, Default, PartialEq, Eq)]
struct Totals {
    calcs: usize,
    local_calcs: usize,
    reachable: usize,
    row_level: usize,
    aggregate: usize,
    aggregate_with_lod: usize,
    table_calc: usize,
    row_level_parameter: usize,
    row_level_parameter_declared_dimension: usize,
    row_level_parameter_view_dimension: usize,
    parameter_dependent: usize,
    own_lod: usize,
    lod_in_closure: usize,
    functions: usize,
    context_filters: usize,
    quick_table_calcs_on_shelves: usize,
    worksheets: usize,
    on_dashboard: usize,
    visible: usize,
}

/// Failures of the invariants, collected so that one run reports all of them.
#[derive(Default)]
struct Failures(Vec<String>);

impl Failures {
    fn check(&mut self, ok: bool, id: &str, what: impl FnOnce() -> String) {
        if !ok {
            self.0.push(format!("{id}: {}", what()));
        }
    }
}

fn is_shelf_or_encoding(place: &Place) -> bool {
    matches!(place, Place::Rows | Place::Columns | Place::Encoding { .. })
}

fn check_invariants(id: &str, model: &SemanticModel, failures: &mut Failures) {
    for (field, calc) in model.calcs().filter(|(field, _)| field.reachable) {
        failures.check(calc.status == CalcStatus::Resolved, id, || {
            format!("reachable calc {} is {:?}", field.id, calc.status)
        });
        for reference in &calc.references {
            failures.check(reference.target.is_some(), id, || {
                format!(
                    "reference {} of {} does not resolve",
                    reference.raw, field.id
                )
            });
        }
    }
    for worksheet in &model.worksheets {
        for usage in worksheet
            .usages
            .iter()
            .filter(|u| is_shelf_or_encoding(&u.place))
        {
            let instance = usage
                .field
                .instance
                .as_ref()
                .and_then(|i| model.instance(i));
            failures.check(usage.field.field.is_some(), id, || {
                format!(
                    "{:?} on {} has no base field",
                    usage.field.reference, worksheet.id
                )
            });
            failures.check(
                instance
                    .is_some_and(|i| !matches!(i.derivation, InstanceDerivation::Unknown { .. })),
                id,
                || {
                    format!(
                        "{:?} on {} has no known derivation",
                        usage.field.reference, worksheet.id
                    )
                },
            );
        }
        if worksheet.visibility.visible {
            failures.check(worksheet.grain.complete, id, || {
                format!("visible worksheet {} has an incomplete grain", worksheet.id)
            });
        }
    }
    for filter in &model.filters {
        failures.check(filter.stage.is_some(), id, || {
            format!("filter {} has no stage", filter.id)
        });
    }
}

fn add_totals(model: &SemanticModel, totals: &mut Totals, functions: &mut BTreeSet<String>) {
    // Calcs placed as a dimension on a shelf or the marks card of a visible view.
    let view_dimensions: BTreeSet<_> = model
        .worksheets
        .iter()
        .filter(|sheet| sheet.visibility.visible)
        .flat_map(|sheet| &sheet.usages)
        .filter(|usage| is_shelf_or_encoding(&usage.place))
        .filter_map(|usage| usage.field.instance.as_ref())
        .filter_map(|id| model.instance(id))
        .filter(|instance| instance.role == ViewRole::Dimension)
        .filter_map(|instance| instance.field.clone())
        .collect();
    for (field, calc) in model.calcs() {
        if field.local {
            totals.local_calcs += 1;
            continue;
        }
        totals.calcs += 1;
        if !field.reachable {
            continue;
        }
        totals.reachable += 1;
        let parameter = !calc.volatility.parameters.is_empty();
        totals.parameter_dependent += usize::from(parameter);
        totals.own_lod += usize::from(calc.lod.own);
        totals.lod_in_closure += usize::from(calc.lod.in_closure);
        functions.extend(calc.functions.iter().map(|f| f.to_uppercase()));
        match calc.level {
            Some(CalcLevel::RowLevel) => {
                totals.row_level += 1;
                if parameter {
                    totals.row_level_parameter += 1;
                    totals.row_level_parameter_declared_dimension +=
                        usize::from(field.role == Some(Role::Dimension));
                    totals.row_level_parameter_view_dimension +=
                        usize::from(view_dimensions.contains(&field.id));
                }
            }
            Some(CalcLevel::Aggregate) => totals.aggregate += 1,
            Some(CalcLevel::AggregateWithLod) => totals.aggregate_with_lod += 1,
            Some(CalcLevel::TableCalc) => totals.table_calc += 1,
            None => {}
        }
    }
    totals.context_filters += model.filters.iter().filter(|f| f.context).count();
    for sheet in &model.worksheets {
        totals.worksheets += 1;
        totals.on_dashboard += usize::from(!sheet.visibility.dashboards.is_empty());
        totals.visible += usize::from(sheet.visibility.visible);
        let shelved: BTreeSet<_> = sheet
            .usages
            .iter()
            .filter(|usage| is_shelf_or_encoding(&usage.place))
            .filter_map(|usage| usage.field.instance.as_ref())
            .collect();
        totals.quick_table_calcs_on_shelves += shelved
            .into_iter()
            .filter_map(|id| model.instance(id))
            .filter(|instance| instance.has_quick_table_calc())
            .count();
    }
}

fn run_corpus() {
    let mut totals = Totals::default();
    let mut failures = Failures::default();
    let mut workbooks = 0;
    let mut functions = BTreeSet::new();
    for (id, path) in rfm_testkit::corpus::all() {
        workbooks += 1;
        let resolution = resolve_file(&path);
        let model = &resolution.model;

        // Output is byte-identical across runs, and the model survives a JSON round trip.
        let json = serde_json::to_string(&resolution).unwrap();
        let again = serde_json::to_string(&resolve_file(&path)).unwrap();
        failures.check(json == again, &id, || {
            "output differs between two runs".to_owned()
        });
        let model_json = serde_json::to_string(model).unwrap();
        let back: SemanticModel = serde_json::from_str(&model_json).unwrap();
        failures.check(&back == model, &id, || {
            "JSON round trip changes the model".to_owned()
        });

        // No dependency cycle; the only diagnostics are the known ones.
        let mut codes: BTreeMap<&str, usize> = BTreeMap::new();
        for diagnostic in resolution.diagnostics.iter() {
            *codes.entry(diagnostic.code.as_str()).or_default() += 1;
        }
        if codes != expected_diagnostics(&id) {
            for diagnostic in resolution.diagnostics.iter() {
                eprintln!("{id}: {} {}", diagnostic.code.as_str(), diagnostic.message);
            }
            failures.check(false, &id, || format!("diagnostics {codes:?}"));
        }

        check_invariants(&id, model, &mut failures);
        add_totals(model, &mut totals, &mut functions);
    }
    if workbooks == 0 {
        assert!(
            !rfm_testkit::corpus::is_required(),
            "the corpus is required but absent: run `cargo xtask corpus fetch`"
        );
        eprintln!("corpus absent; skipped");
        return;
    }
    for failure in &failures.0 {
        eprintln!("{failure}");
    }
    assert!(
        failures.0.is_empty(),
        "{} invariant failures",
        failures.0.len()
    );
    totals.functions = functions.len();
    eprintln!("{totals:#?}");

    // 297 calculated fields on data sources: as the census.
    assert_eq!(totals.calcs, 297);
    // Not in the census: calcs declared only in a worksheet's dependency block.
    assert_eq!(totals.local_calcs, 35);
    // Census 199: it counts every calc listed in the dependency block of a worksheet placed on a
    // dashboard. Three of those are listed only as members of a manual sort of Measure Names on
    // a worksheet whose Measure Names filter excludes them, so they are never computed.
    assert_eq!(totals.reachable, 196);
    // Census 60/65/51/23 over its 199. The census decides the level from text: table calc if a
    // table-calc function name appears in the closure; "aggregate with LOD" if the calc's own
    // text has a braced LOD and an upper-case aggregate name; aggregate if an upper-case
    // aggregate name appears anywhere in the closure; else row-level. Its 3 sort-only calcs are
    // 1 "aggregate with LOD" and 2 "aggregate", so over the 196 it has 60/63/50/23. The
    // resolver classifies the tree, which moves calcs as follows:
    // - 40 census "aggregate with LOD" are row-level: an LOD expression not wrapped in an
    //   aggregate is a row-level value (the other 10 stay aggregate with LOD);
    // - 23 census "aggregate" are aggregate with LOD: they aggregate a calc whose closure holds
    //   an LOD expression;
    // - 18 census "aggregate" are row-level: their only aggregate is inside a referenced LOD
    //   body (the other 22 stay aggregate);
    // - 8 census "row-level" are aggregate: they call aggregates written in lower case, which
    //   the census's case-sensitive patterns miss (the other 52 stay row-level).
    // Row 52 + 40 + 18 = 110; aggregate 22 + 8 = 30; aggregate with LOD 10 + 23 = 33; table
    // calc 23 (identical sets).
    assert_eq!(totals.row_level, 110);
    assert_eq!(totals.aggregate, 30);
    assert_eq!(totals.aggregate_with_lod, 33);
    assert_eq!(totals.table_calc, 23);
    // Census 40 parameter-dependent row-level calcs, 25 of them declared as dimensions: the same
    // definitions over the resolver's (larger) row-level class give 49 and 26. Used as a
    // dimension on a shelf or the marks card of a visible view (not just declared so): 19.
    assert_eq!(totals.row_level_parameter, 49);
    assert_eq!(totals.row_level_parameter_declared_dimension, 26);
    assert_eq!(totals.row_level_parameter_view_dimension, 19);
    // 103 parameter-dependent: as the census.
    assert_eq!(totals.parameter_dependent, 103);
    // Census 53 "containing an LOD expression" counts calcs whose own text has one: the resolver
    // finds 52 among its 196 reachable calcs, the 53rd is one of the three sort-only calcs.
    // Counting the closure (a calc that references an LOD calc), 93.
    assert_eq!(totals.own_lod, 52);
    assert_eq!(totals.lod_in_closure, 93);
    // Census 29. Its pattern (a word followed by `(`) also matches 4 words inside bracketed
    // field names and misses ATTR, ROUND and WEEK, which the corpus writes in lower or mixed
    // case: re-running it gives 34 names, 30 without the false positives; the last one of
    // difference to 29 is not reproducible without the original script. The parser finds
    // 30 + 3 = 33.
    assert_eq!(totals.functions, 33);
    // 55 context filters and 12 quick table calcs on shelves: as the census.
    assert_eq!(totals.context_filters, 55);
    assert_eq!(totals.quick_table_calcs_on_shelves, 12);
    // 112 of 116 worksheets on a dashboard: as the census. One more is visible only in the tooltip
    // of a visible worksheet (viz in tooltip), three only as tabs of their own.
    assert_eq!(totals.worksheets, 116);
    assert_eq!(totals.on_dashboard, 112);
    assert_eq!(totals.visible, 116);
}

#[test]
fn corpus_resolves_with_expected_counts_and_invariants() {
    std::thread::Builder::new()
        .stack_size(STACK_BYTES)
        .spawn(run_corpus)
        .unwrap()
        .join()
        .unwrap();
}
