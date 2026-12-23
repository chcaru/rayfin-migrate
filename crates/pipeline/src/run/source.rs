//! Source dispatch for a run; Tableau keeps its own workbook and capture path.

use std::path::Path;

use rfm_ir::gates::ToolIdentity;

/// A run input tagged by how its reference is obtained.
pub enum SourceRun<'a, Tableau> {
    /// The existing workbook, published view and optional Tableau capture.
    Tableau(Tableau),
    /// A report with an optional capture file and no published Tableau view.
    Report(ReportInput<'a>),
}

/// Inputs for a source-supplied report comparison.
pub struct ReportInput<'a> {
    /// The report's file or project.
    pub file: &'a Path,
    /// The runner reads this input; the comparator must use the bytes it is supplied.
    pub capture: ReportCapture<'a>,
    /// Where the report scorecard is written.
    pub out: &'a Path,
    /// The build that is running the comparison.
    pub tool: ToolIdentity,
}

/// Evidence input for a report. A file's presence is not evidence that it is usable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReportCapture<'a> {
    /// No capture supplied.
    Missing,
    /// The runner reads this file once and supplies its bytes to the comparator for validation.
    File(&'a Path),
}
