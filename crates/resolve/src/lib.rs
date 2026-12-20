//! Resolver: turns the source IR of a workbook into the semantic IR ([`rfm_ir::semantic`]).
//!
//! The extractor keeps the workbook in Tableau's terms: formulas are text and references are
//! names. [`resolve`] gives every field a stable id, parses every calculation with `rfm-calc`
//! and resolves its references, builds the dependency graph and classifies every calculation
//! through it (level, level-of-detail content, volatility, stage), resolves every column
//! instance to a base field and a typed derivation, records every place a worksheet uses a
//! field, decides each worksheet's grain and each filter's order-of-operations stage, works out
//! which worksheets a viewer can see and what they reach, and turns actions into an interaction
//! graph. Findings are diagnostics with `RES` codes ([`codes::CODES`]); nothing that fails to
//! resolve is guessed.
//!
//! # Decisions the planner relies on
//!
//! - **Resolved references** are a side table on each calculation
//!   ([`rfm_ir::semantic::Calc::references`]), keyed by the span of the reference node. The tree
//!   stays the shared [`rfm_ir::calc::Expr`], so the `rfm-calc` visitors and printer apply
//!   unchanged; a planner that meets a field node looks up its span.
//! - **Levels** are computed bottom-up through referenced calculations: a reference to a
//!   calculation has that calculation's level. Mixing row-level and aggregate operands, nesting
//!   aggregates or giving a table calculation a row-level argument makes the calculation
//!   [`rfm_ir::semantic::CalcStatus::Invalid`], as Tableau would reject it.
//! - **Grain** counts dimension instances on rows, columns and every marks-card channel
//!   (`Measure Names` excluded); see [`rfm_ir::semantic::Grain`].
//! - **Filter stages**: extract and data source filters 1, context 2, top-N, condition and set
//!   filters 3, table-calculation filters 8, filters on an instance acting as a measure 6, all
//!   other worksheet filters 4.

pub mod codes;
mod summary;

mod calcs;
mod catalog;
mod names;
mod sheets;

use rfm_ir::Diagnostics;
use rfm_ir::semantic::SemanticModel;
use rfm_ir::workbook::Workbook;
use serde::Serialize;

pub use summary::{CalcCounts, FilterCounts, InstanceCounts, Summary, WorksheetCounts, summarize};

/// The semantic IR of a workbook and what the resolver found on the way.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Resolution {
    /// The semantic IR.
    pub model: SemanticModel,
    /// Findings, in the order they were made (deterministic).
    pub diagnostics: Diagnostics,
}

/// Resolves a workbook.
///
/// Deterministic: the same workbook gives the same resolution, byte for byte once serialized.
/// Formulas may nest up to [`rfm_calc::MAX_DEPTH`] levels and the analysis recurses with them;
/// run on a thread with a large stack (16 MiB is enough) when the input is untrusted.
#[must_use]
pub fn resolve(workbook: &Workbook) -> Resolution {
    let mut diagnostics = Diagnostics::new();
    let mut catalog = catalog::Catalog::build(workbook);
    let infos = calcs::analyze(&mut catalog, &mut diagnostics);
    let output = sheets::build(workbook, &mut catalog, &infos, &mut diagnostics);
    let mut model = SemanticModel {
        workbook: workbook.id.clone(),
        datasources: catalog.datasources,
        fields: catalog.fields.into_values().collect(),
        instances: output.instances,
        filters: output.filters,
        worksheets: output.worksheets,
        actions: output.actions,
        highlighters: sheets::highlighters(workbook),
        parameters: catalog::parameters(workbook),
        locale: workbook.locale.clone(),
        measure_domains: Vec::new(),
    };
    sheets::add_measure_domains(workbook, &mut model);
    Resolution { model, diagnostics }
}
