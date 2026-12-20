//! Stable Access diagnostic codes.
//!
//! `00xx`: package and parts; `01xx`: coverage; `02xx`: tables; `03xx`: queries;
//! `04xx`: relationships; `05xx`: objects and their metadata; `06xx`: forms and their assembly.

use rfm_ir::DiagnosticCode;

/// A part could not be decoded or parsed and its contents were left out.
pub const UNREADABLE_PART: DiagnosticCode = DiagnosticCode::from_static("ACC0001");
/// A part was not read because it would exceed a part or package resource limit.
pub const PART_TOO_LARGE: DiagnosticCode = DiagnosticCode::from_static("ACC0002");
/// The template format is not 2; reading continues.
pub const UNKNOWN_FORMAT: DiagnosticCode = DiagnosticCode::from_static("ACC0003");
/// The inventory's diagnostic limit was reached and findings were left unlisted.
pub const DIAGNOSTIC_LIMIT: DiagnosticCode = DiagnosticCode::from_static("ACC0004");
/// A name exceeds the scalar limit and the object was not read.
pub const NAME_TOO_LONG: DiagnosticCode = DiagnosticCode::from_static("ACC0005");
/// The part is of no known kind and was not read.
pub const UNKNOWN_PART: DiagnosticCode = DiagnosticCode::from_static("ACC0101");
/// An XML element path was not handled.
pub const UNHANDLED_ELEMENT: DiagnosticCode = DiagnosticCode::from_static("ACC0102");
/// An attribute at an XML path was not handled.
pub const UNHANDLED_ATTRIBUTE: DiagnosticCode = DiagnosticCode::from_static("ACC0103");
/// One or more block-text properties or blocks are not represented in the inventory.
pub const UNHANDLED_TEXT: DiagnosticCode = DiagnosticCode::from_static("ACC0104");
/// A field has no stated Access type and the engine is needed to find it.
pub const NO_ACCESS_TYPE: DiagnosticCode = DiagnosticCode::from_static("ACC0201");
/// A field nests deeper than the reader follows.
pub const SUB_FIELD_DEPTH_LIMIT: DiagnosticCode = DiagnosticCode::from_static("ACC0202");
/// A query has a connection string that was not kept.
pub const QUERY_CONNECTION: DiagnosticCode = DiagnosticCode::from_static("ACC0301");
/// A query's SQL is not in the package and must come from the engine.
pub const QUERY_NEEDS_ENGINE: DiagnosticCode = DiagnosticCode::from_static("ACC0302");
/// A relationship does not enforce integrity.
pub const RELATIONSHIP_NOT_ENFORCED: DiagnosticCode = DiagnosticCode::from_static("ACC0401");
/// A relationship refers to missing tables or fields, or its column count disagrees.
pub const RELATIONSHIP_INCOMPLETE: DiagnosticCode = DiagnosticCode::from_static("ACC0402");
/// The navigation pane names an object without a corresponding inventory entry.
pub const OBJECT_WITHOUT_PART: DiagnosticCode = DiagnosticCode::from_static("ACC0501");
/// The package holds a linked table without its schema or rows.
pub const LINK_ONLY: DiagnosticCode = DiagnosticCode::from_static("ACC0502");
/// An object's metadata is missing, disagrees with the part, or shares a table companion.
pub const OBJECT_METADATA: DiagnosticCode = DiagnosticCode::from_static("ACC0503");
/// A navigation pane object has an unknown type code.
pub const UNKNOWN_OBJECT_TYPE: DiagnosticCode = DiagnosticCode::from_static("ACC0504");
/// The later of two objects of one kind and name was assigned a suffixed node id.
pub const DUPLICATE_OBJECT: DiagnosticCode = DiagnosticCode::from_static("ACC0505");
/// A retained value may hold a connection or a credential.
pub const CONNECTION_ADVISORY: DiagnosticCode = DiagnosticCode::from_static("ACC0506");
/// An external source check could not decide whether a statement reads an external source.
pub const EXTERNAL_SOURCE_UNDECIDED: DiagnosticCode = DiagnosticCode::from_static("ACC0507");
/// A control's kind is refused; it is a residue item with a slot.
pub const REFUSED_CONTROL: DiagnosticCode = DiagnosticCode::from_static("ACC0601");
/// An expression is outside the subset, or does arithmetic on exact numbers that is not admitted.
pub const EXPRESSION_NOT_ADMITTED: DiagnosticCode = DiagnosticCode::from_static("ACC0602");
/// A macro is off the closed list and goes to the finishing step.
pub const MACRO_OFF_LIST: DiagnosticCode = DiagnosticCode::from_static("ACC0603");
/// A form allows writes on a source the rule makes read only; it is drawn read only.
pub const WRITES_ON_READ_ONLY_SOURCE: DiagnosticCode = DiagnosticCode::from_static("ACC0604");
/// A subform is not linked by fields.
pub const SUBFORM_NOT_LINKED: DiagnosticCode = DiagnosticCode::from_static("ACC0605");
/// A base default was used for a property the text does not write.
pub const BASE_DEFAULT_USED: DiagnosticCode = DiagnosticCode::from_static("ACC0606");
/// A colour is linked to the theme with no stored colour.
pub const THEME_COLOUR_UNRESOLVED: DiagnosticCode = DiagnosticCode::from_static("ACC0607");
