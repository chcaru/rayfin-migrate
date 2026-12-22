use rfm_ir::{DiagnosticCode, Severity, SourceLocation, SupportLevel};

use crate::{Limit, codes};

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub(crate) enum Reason {
    #[error("An input part is missing or unreadable.")]
    Unavailable,
    #[error("The input format version is not supported.")]
    Version,
    #[error(
        "The visualContainer revision is newer than the newest schema Microsoft had published when this was built. The file was read as 2.13.0."
    )]
    UnpublishedRevision,
    #[error("The reader exceeded an input limit.")]
    Limit(Limit),
    #[error("Save the report in enhanced PBIR format.")]
    Legacy,
    #[error("Supply an unambiguous PBIR and TMDL project.")]
    Layout,
    #[error(
        "An input path is outside the permitted project scope or uses an unsupported path form."
    )]
    UnsafePath,
    #[error("A required field is missing or a value has the wrong shape.")]
    Invalid,
    #[error("The input part is not valid JSON.")]
    Json,
    #[error("The model part is not valid TMDL.")]
    Tmdl,
    #[error("The reader does not recognize this element.")]
    Unhandled,
    #[error("The visual type is not recognized.")]
    UnknownVisual,
    #[error("The reader does not support this construct.")]
    Unsupported,
    #[error("More than one declaration has the same identity.")]
    Duplicate,
    #[error("A reference does not resolve to a unique object.")]
    Reference,
    #[error("A local TMDL model is required to resolve report fields.")]
    External,
    #[error("The visual group hierarchy contains a cycle.")]
    Cycle,
    #[error("A table reference cannot be checked because table files were refused.")]
    ModelDependency,
    #[error("The reader could not reconcile its coverage counts.")]
    CoverageInvariant,
}

impl From<Limit> for Reason {
    fn from(limit: Limit) -> Self {
        Self::Limit(limit)
    }
}

impl Reason {
    pub(crate) fn code(self) -> DiagnosticCode {
        match self {
            Self::Unavailable => codes::PART_UNAVAILABLE,
            Self::Version => codes::UNSUPPORTED_VERSION,
            Self::UnpublishedRevision => codes::UNPUBLISHED_REVISION,
            Self::Limit(_) => codes::READ_LIMIT,
            Self::Legacy => codes::LEGACY_LAYOUT,
            Self::Layout => codes::UNSUPPORTED_LAYOUT,
            Self::UnsafePath => codes::UNSAFE_PATH,
            Self::Invalid => codes::INVALID_VALUE,
            Self::Json => codes::MALFORMED_JSON,
            Self::Tmdl => codes::MALFORMED_TMDL,
            Self::Unhandled => codes::UNHANDLED_ELEMENT,
            Self::UnknownVisual => codes::UNKNOWN_VISUAL,
            Self::Unsupported => codes::UNSUPPORTED_CONSTRUCT,
            Self::Duplicate => codes::DUPLICATE_IDENTITY,
            Self::Reference => codes::DANGLING_REFERENCE,
            Self::External => codes::EXTERNAL_MODEL,
            Self::Cycle => codes::CYCLIC_GROUP,
            Self::ModelDependency => codes::MODEL_DEPENDENCY,
            Self::CoverageInvariant => codes::INTERNAL_ERROR,
        }
    }

    pub(crate) const fn severity(self) -> Severity {
        match self {
            Self::Unhandled
            | Self::UnknownVisual
            | Self::Unsupported
            | Self::External
            | Self::UnpublishedRevision => Severity::Warning,
            _ => Severity::Error,
        }
    }

    pub(crate) const fn support(self) -> Option<SupportLevel> {
        match self {
            Self::Unhandled | Self::UnknownVisual | Self::Unsupported | Self::External => {
                Some(SupportLevel::Unsupported)
            }
            _ => None,
        }
    }

    pub(crate) const fn index(self) -> usize {
        match self {
            Self::Unavailable => 0,
            Self::Version => 1,
            Self::Limit(_) => 2,
            Self::Legacy => 3,
            Self::Layout => 4,
            Self::UnsafePath => 5,
            Self::Unhandled => 6,
            Self::UnknownVisual => 7,
            Self::Unsupported => 8,
            Self::Duplicate => 9,
            Self::Invalid => 10,
            Self::Json => 11,
            Self::Tmdl => 12,
            Self::Reference => 13,
            Self::External => 14,
            Self::Cycle => 15,
            Self::ModelDependency => 16,
            Self::CoverageInvariant => 17,
            Self::UnpublishedRevision => 18,
        }
    }
}

pub(crate) const REASONS: [Reason; 19] = [
    Reason::Unavailable,
    Reason::Version,
    Reason::Limit(Limit {
        bound: crate::Bound::Steps,
        max: 0,
    }),
    Reason::Legacy,
    Reason::Layout,
    Reason::UnsafePath,
    Reason::Unhandled,
    Reason::UnknownVisual,
    Reason::Unsupported,
    Reason::Duplicate,
    Reason::Invalid,
    Reason::Json,
    Reason::Tmdl,
    Reason::Reference,
    Reason::External,
    Reason::Cycle,
    Reason::ModelDependency,
    Reason::CoverageInvariant,
    Reason::UnpublishedRevision,
];

/// Failure to open a usable report root.
///
/// The error text never includes authored values, a parser excerpt or a host path.
#[derive(Debug, Clone, thiserror::Error)]
#[non_exhaustive]
#[error("{reason}")]
pub struct Error {
    reason: Reason,
    /// The refused part and position, if available within the budget.
    pub location: Option<SourceLocation>,
}

impl Error {
    pub(crate) fn new(reason: Reason, location: Option<SourceLocation>) -> Self {
        Self { reason, location }
    }

    pub(crate) const fn reason(&self) -> Reason {
        self.reason
    }

    /// The stable code for this failure.
    #[must_use]
    pub fn code(&self) -> DiagnosticCode {
        self.reason.code()
    }

    /// The named limit, if the reader ran out of budget.
    #[must_use]
    pub fn limit(&self) -> Option<Limit> {
        match self.reason {
            Reason::Limit(limit) => Some(limit),
            _ => None,
        }
    }
}

impl From<Reason> for Error {
    fn from(reason: Reason) -> Self {
        Self::new(reason, None)
    }
}

impl From<Limit> for Error {
    fn from(limit: Limit) -> Self {
        Self::from(Reason::Limit(limit))
    }
}
