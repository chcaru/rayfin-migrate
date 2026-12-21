//! The stages that need no service: extract, resolve and plan.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use rfm_fabric::g0::StagingResult;
use rfm_fabric::statistics::Statistics;
use rfm_ir::DiagnosticCode;
use rfm_ir::plan::{
    BinaryOperator, CompareOutcome, DataPlan, GuardKind, InputTest, ModuleStatus, PlanInput,
    QueryModule, QueryVariant, VariantCase,
};
use rfm_ir::workbook::Workbook;
use rfm_plan::names::KeyCounts;
use rfm_plan::{NameMap, RelationshipKeyValues, StagedColumn, StagedTable};
use rfm_resolve::Resolution;
use serde::Serialize;

use crate::PipelineError;

/// A workbook, extracted and resolved.
#[derive(Debug)]
#[non_exhaustive]
pub struct Loaded {
    /// The workbook file name.
    pub file_name: String,
    /// The workbook in Tableau's terms.
    pub workbook: Workbook,
    /// The semantic IR and the resolver's findings.
    pub resolution: Resolution,
}

/// Opens, extracts and resolves a workbook.
///
/// # Errors
///
/// [`PipelineError::Open`] or [`PipelineError::Extract`].
pub fn load(path: &Path) -> Result<Loaded, PipelineError> {
    let raw = rfm_tableau::open(path).map_err(|source| PipelineError::Open {
        path: path.to_path_buf(),
        source,
    })?;
    let file_name = raw.source.file_name.clone();
    let workbook = rfm_tableau::extract(&raw)
        .map_err(|source| PipelineError::Extract {
            path: path.to_path_buf(),
            source,
        })?
        .workbook;
    let resolution = rfm_resolve::resolve(&workbook);
    Ok(Loaded {
        file_name,
        workbook,
        resolution,
    })
}

/// The clock a census plans under (`cargo xtask census run --as-of`'s default), so that a plan
/// made elsewhere under it can be compared with a census's.
pub const CENSUS_AS_OF: &str = "2026-01-15T12:00:00Z[UTC]";

/// Writes a planning as `migrate plan --out` does, into `dir/<slug of the workbook's stem>/`:
/// `plan.json`, `diagnostics.json`, `derive/<table>.sql`, `queries/<worksheet>.dax` (named by
/// [`crate::run::unique_slug`] in plan order, as a run names them),
/// `remainder/<worksheet>.md` (a blocked worksheet's hand-off), `queries/fused/<name>.dax` and
/// `queries/requests/<name>.dax`. Returns that directory.
///
/// # Errors
///
/// [`PipelineError::Io`] when a file cannot be written, [`PipelineError::Emit`] when a statement
/// cannot be rendered.
pub fn write_offline(
    dir: &Path,
    workbook: &Path,
    model: &rfm_ir::semantic::SemanticModel,
    planning: &rfm_plan::Planning,
) -> Result<PathBuf, PipelineError> {
    let stem = workbook
        .file_stem()
        .map(|s| rfm_plan::names::slug(&s.to_string_lossy()))
        .unwrap_or_default();
    let dir = dir.join(stem);
    let emit = |e: &dyn std::fmt::Display| PipelineError::Emit(e.to_string());
    crate::run::write_json(&dir.join("plan.json"), &planning.plan)?;
    crate::run::write_json(&dir.join("diagnostics.json"), &planning.diagnostics)?;
    for design in &planning.plan.designs {
        for table in
            rfm_plan::sql::derive_sql_with(design, planning.deviation()).map_err(|e| emit(&e))?
        {
            let file = format!("{}.sql", rfm_plan::names::slug(&table.table));
            crate::run::write_text(&dir.join("derive").join(file), &table.sql)?;
        }
    }
    // Named as `run` names them: every worksheet takes a slug in plan order, planned or not.
    let mut used = BTreeSet::new();
    for sheet in &planning.plan.worksheets {
        let slug = crate::run::unique_slug(&sheet.name, &mut used);
        if let Some(query) = &sheet.query {
            let file = format!("{slug}.dax");
            let text = rfm_plan::dax::query(query).map_err(|e| emit(&e))?;
            crate::run::write_text(&dir.join("queries").join(file), &text)?;
        }
    }
    for sheet in &planning.plan.worksheets {
        if let Some(text) = rfm_plan::remainder::render(sheet) {
            let file = format!("{}.md", rfm_plan::names::slug(&sheet.name));
            crate::run::write_text(&dir.join("remainder").join(file), &text)?;
        }
    }
    for fused in &planning.plan.fused {
        let file = format!("{}.dax", fused.name);
        let text = rfm_plan::dax::query(&fused.query).map_err(|e| emit(&e))?;
        crate::run::write_text(&dir.join("queries").join("fused").join(file), &text)?;
    }
    for request in planning.plan.requests.iter().flat_map(|d| &d.requests) {
        let rendered = rfm_plan::requests::saved_request(model, &planning.plan, request)
            .map_err(|e| PipelineError::Emit(format!("{}: {e}", request.name)))?;
        if let Some(rendered) = rendered {
            crate::run::write_text(
                &dir.join("queries")
                    .join("requests")
                    .join(format!("{}.dax", request.name)),
                &rendered.request.text,
            )?;
        }
    }
    Ok(dir)
}

/// The staged tables of a staging result, in the planner's terms: every table that was staged,
/// with every column that was copied.
#[must_use]
pub fn staged_tables(result: &StagingResult) -> Vec<StagedTable> {
    result
        .tables
        .iter()
        .filter(|t| t.status == "succeeded")
        .filter_map(|t| {
            let delta_table = t.delta_table.clone()?;
            let stats = t.delta_stats.as_ref();
            let columns = t
                .columns
                .iter()
                .filter_map(|c| {
                    let delta_name = c.delta_name.clone()?;
                    let column_stats =
                        stats.and_then(|s| s.columns.iter().find(|s| s.name == delta_name));
                    let distinct_count = column_stats.map(|s| s.distinct_count);
                    let null_count = column_stats.map(|s| s.null_count);
                    Some(StagedColumn {
                        name: c.name.clone(),
                        delta_name,
                        delta_type: c.delta_type.clone()?,
                        nullable: c.nullable,
                        distinct_count,
                        case_folded_distinct_count: None,
                        null_count,
                        trailing_space_count: None,
                        non_ascii_count: None,
                        off_grid_count: None,
                        off_scale_counts: None,
                    })
                })
                .collect();
            Some(StagedTable {
                asset: t.extract.clone(),
                schema: t.schema.clone(),
                table: t.table.clone(),
                delta_table,
                columns,
                row_count: stats.map(|s| s.row_count),
            })
        })
        .collect()
}

/// Adds what the statistics of a staged copy record to its staged tables (see
/// [`rfm_fabric::statistics`]). A column the document does not count keeps its statistics
/// absent, which the rules that need them treat as unknown. A distinct count the staging
/// record lacks is taken from the document (both count the same copy the same way); one it has
/// is kept.
pub fn with_statistics(tables: &mut [StagedTable], statistics: &Statistics) {
    // The document can also hold values this build's statistics program does not write, of
    // tables or columns a later program counted and this one does not select (stats.py
    // `tables_to_count`); `Statistics::ran` does not rule them out. Nothing in this build reads
    // them: its rules read statistics only of the columns its program selects.
    for table in tables {
        for column in &mut table.columns {
            if let Some(counted) = statistics.column(&table.delta_table, &column.delta_name) {
                column.case_folded_distinct_count = counted.case_folded_distinct_count;
                column.trailing_space_count = counted.trailing_space_count;
                column.non_ascii_count = counted.non_ascii_count;
                column.off_grid_count = counted.off_grid_count;
                column
                    .off_scale_counts
                    .clone_from(&counted.off_scale_counts);
                column.distinct_count = column.distinct_count.or(counted.distinct_count);
            }
        }
    }
}

/// The relationships of `names` whose keys the statistics program counts on the staged copy of
/// `tables` ([`rfm_plan::relationship_key_values`]), those whose two ends are tables of it, each
/// with its id in the statistics document: a hash of both ends' Delta tables and part
/// expressions, so that a change to either is another relationship.
#[must_use]
pub fn counted_relationships(
    model: &rfm_ir::semantic::SemanticModel,
    names: &NameMap,
    tables: &[StagedTable],
) -> Vec<(String, RelationshipKeyValues)> {
    let staged = |table: &str| tables.iter().any(|t| t.delta_table == table);
    rfm_plan::relationship_key_values(model, names)
        .into_iter()
        .filter(|r| staged(&r.first.delta_table) && staged(&r.second.delta_table))
        .map(|r| {
            let mut parts: Vec<&[u8]> = vec![b"relationship keys 1"];
            for end in [&r.first, &r.second] {
                parts.push(b"end");
                parts.push(end.delta_table.as_bytes());
                parts.extend(end.parts.iter().map(String::as_bytes));
            }
            (crate::freshness::digest(&parts), r)
        })
        .collect()
}

/// Adds to `names` what the statistics of a staged copy count of the keys of its relationships
/// ([`counted_relationships`]), as this build's statistics program counted them; a relationship
/// the document does not count, or whose counts another program left, keeps its counts absent,
/// which rule R2.11 treats as unknown.
pub fn with_key_counts(
    names: &mut NameMap,
    model: &rfm_ir::semantic::SemanticModel,
    tables: &[StagedTable],
    statistics: &Statistics,
) {
    let counts = |k: rfm_fabric::statistics::KeyStatistics| KeyCounts {
        distinct: k.distinct,
        null_keys: k.null_keys,
        unmatched: k.unmatched,
    };
    let program = crate::freshness::statistics_key();
    for (id, keys) in counted_relationships(model, names, tables) {
        if let Some(counted) = statistics
            .relationship(&id)
            .filter(|r| r.program.as_deref() == Some(program.as_str()))
        {
            names.set_key_counts(
                &keys.datasource,
                keys.index,
                counts(counted.first),
                counts(counted.second),
            );
        }
    }
}

/// Per worksheet, whether it was planned or what blocks it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct PlanReport {
    /// The workbook file name.
    pub workbook: String,
    /// Worksheets planned.
    pub planned: usize,
    /// Worksheets blocked.
    pub blocked: usize,
    /// For each construct, the number of worksheets it blocks.
    pub constructs: BTreeMap<String, usize>,
    /// The planned worksheets' query modules that serve every state.
    pub modules_complete: usize,
    /// The planned worksheets' query modules that leave some states unserved.
    pub modules_partial: usize,
    /// The planned worksheets whose query carries runtime guards: it can refuse at query time,
    /// and the app then shows a message where Tableau shows a chart.
    pub guarded: usize,
    /// The planned worksheets whose query answers over the capacity's budget (`groupingMembers`).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub warned: usize,
    /// What the dashboards' requests issue: fused queries and worksheets' own queries.
    pub issuers: usize,
    /// The dashboards' requests (`rfm_ir::plan::DataPlan::requests`).
    pub requests: usize,
    /// For each reason, the on-select filter actions whose selection the plan does not apply to
    /// some planned targets, and those targets (`rfm_ir::plan::DataPlan::unserved_actions`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub unserved_actions: BTreeMap<String, UnservedCount>,
    /// Every worksheet the plan covers, in plan order.
    pub worksheets: Vec<SheetStatus>,
}

/// How many filter actions a reason leaves unserved, and on how many planned targets.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct UnservedCount {
    /// The actions.
    pub actions: usize,
    /// The planned targets, counted once per action.
    pub targets: usize,
}

/// One worksheet of a [`PlanReport`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct SheetStatus {
    /// The worksheet name.
    pub name: String,
    /// Whether it has a query plan.
    pub planned: bool,
    /// What blocks it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blockers: Vec<BlockerLine>,
    /// Its query module's status, when it is planned.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub module: Option<ModuleStatus>,
    /// The states its module leaves unserved.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unserved: Vec<UnservedLine>,
    /// The runtime guards its query carries in the saved state, in the order it checks them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub guards: Vec<GuardKind>,
    /// What its query answers over the capacity's budget, when it is planned.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<BlockerLine>,
}

/// States a worksheet's query module leaves unserved.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct UnservedLine {
    /// The states, one condition per case, with the inputs' captions.
    pub when: Vec<String>,
    /// The constructs that leave them unserved.
    pub constructs: Vec<String>,
    /// The check a run names each case by, with the worksheet as its subject, in the order of
    /// `when` ([`rfm_plan::template::UnservedCheck`]).
    pub checks: Vec<String>,
}

/// One blocker of a worksheet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct BlockerLine {
    /// The diagnostic code (`PLN…`).
    pub code: DiagnosticCode,
    /// The construct, a short stable label.
    pub construct: String,
    /// Details.
    pub message: String,
}

/// Summarizes a plan per worksheet.
#[must_use]
pub fn plan_report(file_name: &str, plan: &DataPlan) -> PlanReport {
    let requests = || plan.requests.iter().flat_map(|d| &d.requests);
    let mut constructs: BTreeMap<String, usize> = BTreeMap::new();
    let worksheets: Vec<SheetStatus> = plan
        .worksheets
        .iter()
        .map(|w| {
            let mut seen: Vec<&str> = w
                .blockers
                .iter()
                .map(|b| match b.construct.split_once(':') {
                    Some(("multipleTables", _)) => "multipleTables",
                    _ => b.construct.as_str(),
                })
                .collect();
            seen.sort_unstable();
            seen.dedup();
            for construct in seen {
                *constructs.entry(construct.to_owned()).or_default() += 1;
            }
            SheetStatus {
                name: w.name.clone(),
                planned: w.query.is_some() || w.nothing.is_some(),
                module: w.module.as_ref().map(|m| m.status),
                unserved: w
                    .module
                    .as_ref()
                    .map(|m| unserved(&plan.inputs, m))
                    .unwrap_or_default(),
                guards: w.guards.iter().map(|g| g.kind).collect(),
                blockers: w
                    .blockers
                    .iter()
                    .map(|b| BlockerLine {
                        code: b.code.clone(),
                        construct: b.construct.clone(),
                        message: b.message.clone(),
                    })
                    .collect(),
                warnings: w
                    .warnings
                    .iter()
                    .map(|b| BlockerLine {
                        code: b.code.clone(),
                        construct: b.construct.clone(),
                        message: b.message.clone(),
                    })
                    .collect(),
            }
        })
        .collect();
    let planned = worksheets.iter().filter(|w| w.planned).count();
    let modules = |status| {
        worksheets
            .iter()
            .filter(|w| w.module == Some(status))
            .count()
    };
    PlanReport {
        workbook: file_name.to_owned(),
        planned,
        blocked: worksheets.len() - planned,
        constructs,
        modules_complete: modules(ModuleStatus::Complete),
        modules_partial: modules(ModuleStatus::Partial),
        guarded: worksheets.iter().filter(|w| !w.guards.is_empty()).count(),
        warned: worksheets.iter().filter(|w| !w.warnings.is_empty()).count(),
        issuers: requests().map(|r| r.issuers.len()).sum(),
        requests: requests().count(),
        unserved_actions: plan
            .unserved_actions
            .iter()
            .fold(BTreeMap::new(), |mut out, u| {
                let count: &mut UnservedCount =
                    out.entry(u.reason.as_str().to_owned()).or_default();
                count.actions += 1;
                count.targets += u.targets.len();
                out
            }),
        worksheets,
    }
}

#[allow(clippy::trivially_copy_pass_by_ref)]
fn is_zero(n: &usize) -> bool {
    *n == 0
}

/// The unserved variants of `module`, their conditions written with the captions of `inputs`.
fn unserved(inputs: &[PlanInput], module: &QueryModule) -> Vec<UnservedLine> {
    let mut checks = rfm_plan::template::unserved_checks(module).into_iter();
    module
        .variants
        .iter()
        .filter_map(|v| match v {
            QueryVariant::Unserved { when, constructs } => Some(UnservedLine {
                checks: checks
                    .by_ref()
                    .take(when.len().max(1))
                    .map(|c| c.check)
                    .collect(),
                when: if when.is_empty() {
                    vec!["any state no other variant serves".to_owned()]
                } else {
                    when.iter().map(|case| case_text(inputs, case)).collect()
                },
                constructs: constructs.clone(),
            }),
            QueryVariant::Empty { .. } | QueryVariant::Served { .. } => None,
        })
        .collect()
}

/// How Tableau writes a comparison.
fn symbol(op: BinaryOperator) -> &'static str {
    match op {
        BinaryOperator::Add => "+",
        BinaryOperator::Sub => "-",
        BinaryOperator::Mul => "*",
        BinaryOperator::Div => "/",
        BinaryOperator::Eq => "=",
        BinaryOperator::Ne => "<>",
        BinaryOperator::Lt => "<",
        BinaryOperator::Le => "<=",
        BinaryOperator::Gt => ">",
        BinaryOperator::Ge => ">=",
        BinaryOperator::And => "AND",
        BinaryOperator::Or => "OR",
    }
}

/// A case as text: `Metric is "Sales" or "Profit"`, `Threshold > 10 is false`, joined by
/// `and`.
fn case_text(inputs: &[PlanInput], case: &VariantCase) -> String {
    let caption = |id: &str| {
        inputs
            .iter()
            .find(|i| i.id() == id)
            .map_or(id, |i| match i {
                PlanInput::Parameter { caption, .. } | PlanInput::Filter { caption, .. } => {
                    caption.as_str()
                }
                PlanInput::Clock { value_type, .. } => {
                    if *value_type == rfm_ir::plan::ScalarType::Date {
                        "TODAY()"
                    } else {
                        "NOW()"
                    }
                }
            })
            .to_owned()
    };
    let value = |v| rfm_plan::template::value_text(v).unwrap_or_else(|| "null".to_owned());
    case.tests
        .iter()
        .map(|t| match t {
            InputTest::OneOf { input, values } => format!(
                "{} is {}",
                caption(input),
                values.iter().map(value).collect::<Vec<_>>().join(" or ")
            ),
            InputTest::Compare {
                input,
                op,
                value: c,
                outcome,
            } => format!(
                "{} {} {} is {}",
                caption(input),
                symbol(*op),
                value(c),
                match outcome {
                    CompareOutcome::True => "true",
                    CompareOutcome::False => "false",
                    CompareOutcome::Undecided => "left to the query",
                }
            ),
            InputTest::KeepsAll { input, outcome } => format!(
                "the filter on {} {} every row",
                caption(input),
                if *outcome { "keeps" } else { "does not keep" }
            ),
            InputTest::HasNull { input, outcome } => format!(
                "the filter on {} {} null",
                caption(input),
                if *outcome {
                    "selects"
                } else {
                    "does not select"
                }
            ),
            InputTest::IsEmpty { input, outcome, .. } => format!(
                "the filter on {} selects {} measure",
                caption(input),
                if *outcome { "no" } else { "at least one" }
            ),
        })
        .collect::<Vec<_>>()
        .join(" and ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn document() -> Statistics {
        serde_json::from_value(serde_json::json!({
            "schemaVersion": 1, "stagingId": "s", "runs": [],
            "tables": [{"deltaTable": "t", "columns": [
                {"name": "a", "distinctCount": 3, "caseFoldedDistinctCount": 2,
                 "nonAsciiCount": 0, "offGridCount": 5}]}]
        }))
        .expect("a statistics document")
    }

    fn table(distinct_count: Option<u64>) -> StagedTable {
        StagedTable {
            asset: "x.hyper".to_owned(),
            schema: "Extract".to_owned(),
            table: "Extract".to_owned(),
            delta_table: "t".to_owned(),
            columns: vec![StagedColumn {
                name: "A".to_owned(),
                delta_name: "a".to_owned(),
                delta_type: "string".to_owned(),
                nullable: true,
                distinct_count,
                case_folded_distinct_count: None,
                null_count: None,
                trailing_space_count: None,
                non_ascii_count: None,
                off_grid_count: None,
                off_scale_counts: None,
            }],
            row_count: None,
        }
    }

    #[test]
    fn relationship_refusals_tally_under_multiple_tables() {
        let plan: DataPlan = serde_json::from_value(serde_json::json!({
            "workbook": "workbook:relationships",
            "worksheets": [
                {"worksheet": "worksheet:legacy", "name": "Legacy", "blockers": [{
                    "code": "PLN0003", "construct": "multipleTables", "message": "legacy refusal"
                }]},
                {"worksheet": "worksheet:lookup", "name": "Lookup", "blockers": [{
                    "code": "PLN0003", "construct": "multipleTables:manyToMany", "message": "lookup refusal"
                }]}
            ]
        }))
        .expect("a plan with one legacy refusal and one lookup refusal");
        let report = plan_report("relationships.twb", &plan);
        assert_eq!(
            report.constructs,
            BTreeMap::from([("multipleTables".to_owned(), 2)])
        );
        assert_eq!(
            report.worksheets[1].blockers[0].construct,
            "multipleTables:manyToMany"
        );
    }

    #[test]
    fn a_staging_record_without_distinct_counts_takes_the_documents() {
        // A staging record with no per-column statistics (the scale harness writes one) must
        // still let the case-variants rule compare the document's two counts; without the
        // distinct count the comparison is unknown and the column blocks as missing.
        let mut tables = vec![table(None)];
        with_statistics(&mut tables, &document());
        let column = &tables[0].columns[0];
        assert_eq!(column.distinct_count, Some(3));
        assert_eq!(column.case_folded_distinct_count, Some(2));
        // The rules for primary collations and time stamps read the binding's copies.
        assert_eq!(column.non_ascii_count, Some(0));
        assert_eq!(column.off_grid_count, Some(5));

        let mut tables = vec![table(Some(3))];
        with_statistics(&mut tables, &document());
        assert_eq!(tables[0].columns[0].distinct_count, Some(3));
    }

    #[test]
    fn a_relationships_key_counts_are_read_by_an_id_of_both_ends() {
        let xml = include_str!("../../plan/tests/fixtures/relationship_composite.twb")
            .replace("\r\n", "\n");
        let raw = rfm_tableau::read(
            std::io::Cursor::new(xml.as_bytes()),
            "Composite.twb",
            &rfm_tableau::Limits::default(),
        )
        .expect("the fixture");
        let workbook = rfm_tableau::extract(&raw).expect("the fixture").workbook;
        let model = rfm_resolve::resolve(&workbook).model;
        let names = NameMap::synthetic(&workbook);
        let staged = |delta_table: &str| StagedTable {
            delta_table: delta_table.to_owned(),
            columns: Vec::new(),
            ..table(None)
        };
        let tables = [staged("sales_1a2b"), staged("targets_3c4d")];
        let counted = counted_relationships(&model, &names, &tables);
        assert_eq!(counted.len(), 1, "{counted:?}");
        let (id, keys) = &counted[0];
        assert_eq!(id.len(), 64);
        // An end that is not a table of the copy is not counted on it.
        assert!(counted_relationships(&model, &names, &tables[1..]).is_empty());

        let document = |program: Option<&str>| -> Statistics {
            let mut entry = serde_json::json!({"id": id,
                "first": {"distinct": 6, "nullKeys": 1, "unmatched": 2},
                "second": {"distinct": 6, "nullKeys": 0, "unmatched": 0}});
            if let Some(program) = program {
                entry["program"] = serde_json::json!(program);
            }
            serde_json::from_value(serde_json::json!({
                "schemaVersion": 1, "stagingId": "s", "runs": [], "tables": [],
                "relationships": [entry]
            }))
            .expect("a statistics document")
        };
        let program = crate::freshness::statistics_key();
        let mut with = names.clone();
        with_key_counts(&mut with, &model, &tables, &document(Some(&program)));
        let relationship = &with.sources[&keys.datasource].relationships[keys.index];
        let first = relationship.first.counts.expect("the first end's counts");
        assert_eq!(
            (first.distinct, first.null_keys, first.unmatched),
            (6, 1, 2)
        );
        assert!(relationship.second.counts.is_some());
        // Counts another statistics program left, or one that did not record itself, are not
        // this build's: they stay unknown.
        for other in [Some("0123456789abcdef"), None] {
            let mut stale = names.clone();
            with_key_counts(&mut stale, &model, &tables, &document(other));
            assert_eq!(stale, names, "{other:?}");
        }
        // A document of other ends leaves the counts unknown.
        let mut without = names.clone();
        with_key_counts(
            &mut without,
            &model,
            &tables,
            &document_without_relationships(),
        );
        assert_eq!(without, names);
    }

    fn document_without_relationships() -> Statistics {
        document()
    }
}
