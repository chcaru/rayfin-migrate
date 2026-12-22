//! Diagnostic codes of the Power BI reader.

use rfm_ir::DiagnosticCode;

/// A required input part is missing or cannot be read.
pub const PART_UNAVAILABLE: DiagnosticCode = DiagnosticCode::from_static("PBI0001");

/// A schema URI or payload version is not in the exact reader profile.
pub const UNSUPPORTED_VERSION: DiagnosticCode = DiagnosticCode::from_static("PBI0002");
/// The read stopped at a configured limit.
pub const READ_LIMIT: DiagnosticCode = DiagnosticCode::from_static("PBI0003");
/// The report uses the legacy single-file layout.
pub const LEGACY_LAYOUT: DiagnosticCode = DiagnosticCode::from_static("PBI0004");
/// The project has an unsupported or ambiguous layout.
pub const UNSUPPORTED_LAYOUT: DiagnosticCode = DiagnosticCode::from_static("PBI0005");
/// A part path is not confined to the project or is not portable.
pub const UNSAFE_PATH: DiagnosticCode = DiagnosticCode::from_static("PBI0006");
/// The reader could not reconcile its own coverage counts.
pub const INTERNAL_ERROR: DiagnosticCode = DiagnosticCode::from_static("PBI0007");
/// A visual container declares an unpublished revision and was read as an older revision.
pub const UNPUBLISHED_REVISION: DiagnosticCode = DiagnosticCode::from_static("PBI0008");
/// An input element has no rule in this reader.
pub const UNHANDLED_ELEMENT: DiagnosticCode = DiagnosticCode::from_static("PBI0101");
/// A visual type is not recognized.
pub const UNKNOWN_VISUAL: DiagnosticCode = DiagnosticCode::from_static("PBI0102");
/// A known input construct has no reader mapping.
pub const UNSUPPORTED_CONSTRUCT: DiagnosticCode = DiagnosticCode::from_static("PBI0103");
/// Two objects in one scope declare the same identity.
pub const DUPLICATE_IDENTITY: DiagnosticCode = DiagnosticCode::from_static("PBI0104");
/// An input value is missing, has the wrong type, or is ambiguous.
pub const INVALID_VALUE: DiagnosticCode = DiagnosticCode::from_static("PBI0201");
/// Syntax or encoding prevented reading a JSON part.
pub const MALFORMED_JSON: DiagnosticCode = DiagnosticCode::from_static("PBI0301");
/// Syntax or encoding prevented reading a TMDL part.
pub const MALFORMED_TMDL: DiagnosticCode = DiagnosticCode::from_static("PBI0302");
/// A local reference does not resolve to a unique object.
pub const DANGLING_REFERENCE: DiagnosticCode = DiagnosticCode::from_static("PBI0401");
/// The report has no local model binding.
pub const EXTERNAL_MODEL: DiagnosticCode = DiagnosticCode::from_static("PBI0402");
/// A visual group is in a parent cycle.
pub const CYCLIC_GROUP: DiagnosticCode = DiagnosticCode::from_static("PBI0403");
/// A present semantic model was not scanned by this reader version.
pub const MODEL_UNSCANNED: DiagnosticCode = DiagnosticCode::from_static("PBI0404");
/// A model table reference cannot be checked because table identities were not read.
pub const MODEL_DEPENDENCY: DiagnosticCode = DiagnosticCode::from_static("PBI0405");
