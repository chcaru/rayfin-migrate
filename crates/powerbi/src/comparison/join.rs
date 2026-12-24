//! Join a saved Power BI project and a strict capture through a typed query boundary.
//! The caller verifies the revision and execution context; this module has no service client.

use std::path::Path;

use rfm_ir::gates::ReportVisualReason as Reason;

use crate::{
    inventory::Inventory,
    produce::{self, Production, VisualBinding},
};

use super::{Capture, VisualComparison, WindowCheck};

mod result;
mod scope;
mod state;
pub use result::{
    Atom, Band, ProjectedTable, ResultColumn, ResultRow, TypedResult, project_result,
};
use scope::unique;

/// A saved project and the app input emitted from it.
pub struct ComparisonProject {
    inventory: Inventory,
    production: Production,
    definition: crate::budget::Index<crate::budget::Buffer>,
}

/// Failure to load the local comparison inputs.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum OpenError {
    /// The project could not be read or produced.
    #[error(transparent)]
    Project(#[from] crate::Error),
    /// The independently read project does not correspond to the producer's input.
    #[error("the local Power BI project changed while opening it")]
    ProjectChanged,
}

/// Strict capture reader disposition; invalid input is not a query failure.
#[derive(Clone, Copy)]
pub enum Evidence<'a> {
    /// No record supplied.
    Missing,
    /// A supplied record failed strict reading.
    Invalid,
    /// A record accepted by the strict reader.
    Capture(&'a Capture),
}

/// A caller-supplied revision check, not an assertion from the capture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Revision {
    /// Model and report are independently verified, with an unchanged refresh epoch.
    /// The caller must establish that the opened project is the definition at those revisions.
    Verified,
    /// The expected report or model revision is unpublished.
    Unpublished,
    /// The expected revision or epoch differs, or cannot be established.
    Mismatch,
}

impl Revision {
    fn hold(self) -> Option<Reason> {
        match self {
            Self::Verified => None,
            Self::Unpublished => Some(Reason::UnpublishedRevision),
            Self::Mismatch => Some(Reason::RevisionMismatch),
        }
    }
}

/// Independently established run settings. None are inferred from the capture.
#[derive(Clone, Copy)]
pub struct Settings<'a> {
    /// Trusted report ID, compared with the capture and used to own report filters.
    pub report_id: &'a str,
    /// Independently checked report definition revision.
    pub report_revision: &'a str,
    /// Independently checked target model ID.
    pub model_id: &'a str,
    /// Independently checked model definition revision.
    pub model_revision: &'a str,
    /// Independently checked completed refresh epoch.
    pub data_epoch: &'a str,
    /// Verified application and engine locale.
    pub locale: &'a str,
    /// Verified viewport in CSS pixels.
    pub viewport: [u32; 2],
    /// Verified tag for the effective filters and roles of the signed-in caller.
    pub security_context: &'a str,
    /// Revision and epoch check before any request.
    pub revision: Revision,
    /// Exact page and visual pairs proved unreduced and uncapped independently of the capture.
    pub no_reduction: &'a [(&'a str, &'a str)],
}

/// A static app query and its exact owner. Dynamic app requests are not supported.
#[derive(Clone, Copy)]
pub struct AppRequest<'a> {
    binding: &'a VisualBinding,
    dax: &'a str,
}

impl AppRequest<'_> {
    /// Technical PBIR owner page.
    pub fn page(&self) -> &str {
        &self.binding.page
    }
    /// Technical PBIR owner visual.
    pub fn visual(&self) -> &str {
        &self.binding.visual
    }
    /// Name of the unique emitted query module.
    pub fn module(&self) -> &str {
        &self.binding.query
    }
    /// Original DAX of the module, without rewriting.
    pub fn dax(&self) -> &str {
        self.dax
    }
    /// Static modules have no bound arguments.
    pub const fn arguments(&self) -> [(); 0] {
        []
    }
}

/// A separate per-visual count: distinct detail groups at full grain for which a measure
/// is not BLANK, with no total bands, row limit or reduction.
pub struct CountPlan<'a> {
    binding: &'a VisualBinding,
    filters: Vec<super::Filter>,
}

impl CountPlan<'_> {
    /// Page owning the visual.
    pub fn page(&self) -> &str {
        &self.binding.page
    }
    /// Visual owning this count, independently of other visuals on the page.
    pub fn visual(&self) -> &str {
        &self.binding.visual
    }
    /// Displayed grouping fields, not technical sort fields.
    pub fn groups(&self) -> impl Iterator<Item = &produce::ColumnBinding> {
        self.binding.columns.iter().filter(|c| c.role == "group")
    }
    /// Measures used in the nonblank predicate, with aggregate functions preserved.
    pub fn measures(&self) -> impl Iterator<Item = &produce::ColumnBinding> {
        self.binding
            .columns
            .iter()
            .filter(|c| matches!(c.role, "measure" | "aggregate"))
    }
    /// Applicable certified observed filters, after independent state agreement.
    pub fn filters(&self) -> &[super::Filter] {
        &self.filters
    }
}

/// Source-neutral failure of a request, without engine bodies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueryFailure {
    /// The engine refused the request.
    Refused,
    /// A query time limit was reached.
    TimedOut,
    /// A query memory limit was reached.
    MemoryLimit,
    /// Auth, throttling or network prevented execution.
    NotRun,
    /// The answer could not be read in full.
    Incomplete,
}

/// Disposition of a requested completeness count, separate from the app query verdict.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CountDisposition {
    /// Valid scalar.
    Read,
    /// The count request did not return a complete answer.
    QueryFailed(QueryFailure),
    /// The answer was not a nonnegative `[GroupCount]` scalar.
    InvalidShape,
    /// The caller could not verify the revision and epoch after the count.
    Unverified(Revision),
}

/// A decoded result and the caller's independent check after that request.
pub struct Reply {
    /// Revision and epoch check after the request, even if execution failed.
    pub revision: Revision,
    /// Complete typed result, or the execution disposition.
    pub result: Result<TypedResult, QueryFailure>,
}

/// Execution boundary. Implementations must not mark unread or truncated data as complete.
/// Run both requests against the attested model, principal and locale; check revision and refresh
/// again after each request.
pub trait QueryBoundary {
    /// Run the app's static DAX and unchanged arguments.
    fn app(&mut self, request: AppRequest<'_>) -> Reply;
    /// Obtain one uncapped detail row with an I64 `[GroupCount]`, independently of the app result.
    fn count(&mut self, request: CountPlan<'_>) -> Reply;
    /// Verified engine order for this result, including null and collation semantics.
    fn engine_order(&self, _page: &str, _visual: &str) -> Option<&[super::SortKey]> {
        None
    }
}

/// Comparison of the expected project scope, not a run scorecard.
#[derive(Debug)]
pub struct ReportComparison {
    /// Expected PBIR pages, including pages without comparable visuals.
    pub pages: Vec<PageResult>,
    /// Captured page IDs with no exact PBIR page.
    pub extra_pages: Vec<String>,
    /// Combined visual verdict.
    pub outcome: RollUp,
}

/// Per-page scope reconciliation.
#[derive(Debug)]
pub struct PageResult {
    /// Technical PBIR page name; empty when it could not be read.
    pub id: String,
    /// This page has no exact counterpart in supplied evidence.
    pub missing: bool,
    /// More than one PBIR page declares this technical name.
    pub ambiguous: bool,
    /// PBIR visual IDs excluded by their saved classification.
    pub excluded: Vec<(String, Exclusion)>,
    /// Captured data visual IDs with no exact PBIR visual on this page.
    pub extra_visuals: Vec<String>,
    /// Every in-scope PBIR visual, including placeholders.
    pub visuals: Vec<VisualResult>,
    /// Combined verdict; zero scope cannot match.
    pub outcome: RollUp,
}

/// An explicit exclusion from comparison scope.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Exclusion {
    /// A visual group container.
    Group,
    /// A hidden page, visual or ancestor group.
    Hidden,
    /// A tooltip-only page.
    Tooltip,
    /// A known non-data visual or a selector.
    NonData,
}

/// One verdict, without the cells or query text.
#[derive(Debug)]
pub struct VisualResult {
    /// Exact PBIR technical visual name; empty if unreadable.
    pub id: String,
    /// Producer placeholder code or a join refusal (`notProduced`, `visualGroup`).
    pub refusal: Option<String>,
    /// The value verdict and statistics as judged by the native comparison.
    pub values: VisualComparison,
    /// Captured detail rows, when the comparison reached a usable native table.
    pub capture_detail_rows: Option<usize>,
    /// Candidate detail rows, when the comparison reached a usable native table.
    pub candidate_detail_rows: Option<usize>,
    /// Independent, validated nonblank group count, when available.
    pub full_count: Option<usize>,
    /// Disposition of the count request, or `None` if it was not requested.
    pub count_disposition: Option<CountDisposition>,
    /// Separate offline-only window diagnostic.
    pub window: WindowCheck,
}

/// Aggregate outcome for a non-service comparison.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RollUp {
    /// Every visual in nonempty, fully reconciled scope matched.
    Matched,
    /// At least one visual matched, but not every in-scope visual matched or scope is unreconciled.
    PartiallyCompared,
    /// Nothing was judged or matched.
    NotCompared,
    /// At least one visual failed.
    Failed,
}
