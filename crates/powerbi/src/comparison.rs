//! Read Power BI capture evidence, compare native values, and join project visuals to typed replies.

#![allow(
    clippy::disallowed_types,
    clippy::disallowed_methods,
    reason = "The capture and native tables have their own byte, column, row and matching budgets"
)]

mod capture;
mod count;
pub mod join;
mod values;

pub use capture::{
    Basis, Capture, Column, ColumnRole, Direction, Filter, NativeType, Page, Part, RowRole,
    SortKey, State, Visual, VisualSort,
};
pub use count::CountPlanError;
pub use values::{
    Candidate, MeasureStats, NativeRow, NativeTable, Projection, StatisticsCoverage,
    VisualComparison, WindowCheck, compare_visual, decimal4_units, projection_id,
};

/// Why a capture could not be used, without repeating its contents.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// Structurally invalid or unsupported evidence.
    #[error("invalid Power BI capture: {0}")]
    Capture(#[from] CaptureIssue),
    /// Evidence could not be read.
    #[error("cannot read Power BI capture")]
    Io(#[from] std::io::Error),
    /// Malformed JSON, a missing, unknown or duplicate field, or a wrongly typed value.
    #[error("invalid Power BI capture JSON")]
    Json,
    /// Invalid JSON text or a duplicate key, with the parser's position.
    #[error("invalid Power BI capture JSON at line {line}, column {column}")]
    JsonAt {
        /// One-based line number.
        line: usize,
        /// Column reported by the JSON parser.
        column: usize,
    },
    /// Structurally invalid evidence at the given inventory position.
    #[error("invalid Power BI capture at zero-based page {page}{suffix}: {issue}",
        suffix = visual_suffix(*.visual))]
    Located {
        /// The stable refusal.
        issue: CaptureIssue,
        /// Zero-based page position.
        page: usize,
        /// Zero-based visual position, if applicable.
        visual: Option<usize>,
    },
}

fn visual_suffix(visual: Option<usize>) -> String {
    visual.map_or_else(String::new, |index| format!(", visual {index}"))
}

impl Error {
    /// The stable capture issue, with or without a location.
    #[must_use]
    pub fn issue(&self) -> Option<CaptureIssue> {
        match self {
            Self::Capture(issue) | Self::Located { issue, .. } => Some(*issue),
            _ => None,
        }
    }

    fn at(self, page: usize, visual: Option<usize>) -> Self {
        match self {
            Self::Capture(issue) => Self::Located {
                issue,
                page,
                visual,
            },
            other => other,
        }
    }
}

/// Stable record refusals; none is a failure of the app.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum CaptureIssue {
    /// A record limit was exceeded.
    #[error("limit")]
    Limit,
    /// Unknown version, missing completion or invalid report/model metadata.
    #[error("envelope")]
    Envelope,
    /// The page or visual inventory does not reconcile.
    #[error("inventory")]
    Inventory,
    /// The recorded state key differs from the computed key.
    #[error("stateKey")]
    StateKey,
    /// State could not be represented unambiguously.
    #[error("ambiguousState")]
    AmbiguousState,
    /// Visual projection or row bands are inconsistent.
    #[error("visualShape")]
    VisualShape,
    /// Binding, channel or timestamp does not reconcile.
    #[error("provenance")]
    Provenance,
    /// Window bounds, sort, or row counts could not describe these rows.
    #[error("windowMetadata")]
    WindowMetadata,
    /// A claimed basis is untested or conflicts with reduction metadata.
    #[error("uncertifiedCompleteness")]
    UncertifiedCompleteness,
}
