//! Whole-workbook captures: the sheets a workbook lists, and the views they were read from.
//!
//! A view shows its own sheet and, when the workbook shows tabs, the other visible tabs; a
//! dashboard that is hidden, or not a tab, is reached only by opening its own address. A
//! whole-workbook capture opens the published view, then the address of each listed sheet that
//! holds a worksheet no view read yet, and merges the sheets it reads into the published view's
//! default scenario, each marked with the view it was read from ([`super::SheetCapture::view`]).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{CaptureClock, Failure, Size};

/// A sheet the workbook lists (on Tableau Public: the signed-out workbook endpoint, hidden
/// sheets included), and what the whole-workbook capture did with it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ListedSheet {
    /// Sheet name, as the listing gives it.
    pub name: String,
    /// The sheet's own view address. Not always the name without spaces: a sheet renamed after
    /// it was first published keeps its first address.
    pub url: String,
    /// What was done with it.
    pub status: ListedStatus,
    /// Why it could not be read, when `status` is `failed`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<Failure>,
    /// The viewport the sheet was read in, when it was opened and that was not the document's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub viewport: Option<Size>,
}

/// What a whole-workbook capture did with a listed sheet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ListedStatus {
    /// Read in the published view (it is one of its published sheets).
    Published,
    /// Not opened: it is a worksheet that a view already read.
    Reached,
    /// Opened at its own address; the sheets that hold worksheets no earlier view read are in
    /// the document, marked with this address.
    Captured,
    /// Opened at its own address, but it held only worksheets that earlier views read; nothing
    /// of it was kept.
    NothingNew,
    /// Opened at its own address and could not be read; its worksheets are absent.
    Failed,
}

impl ListedStatus {
    /// The status as serialized, for example `nothingNew`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Published => "published",
            Self::Reached => "reached",
            Self::Captured => "captured",
            Self::NothingNew => "nothingNew",
            Self::Failed => "failed",
        }
    }
}

/// When one of the other views of a whole-workbook capture was read; volatile like the rest of
/// the provenance.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ViewProvenance {
    /// The view's address, as in [`ListedSheet::url`].
    pub url: String,
    /// When its capture started, RFC 3339 in UTC. A worksheet read in this view that reads the
    /// clock (`TODAY()`, `NOW()`, a relative date filter) is judged at this instant, not at the
    /// document's.
    pub captured_at: String,
    /// The clock its page ran on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clock: Option<CaptureClock>,
}
