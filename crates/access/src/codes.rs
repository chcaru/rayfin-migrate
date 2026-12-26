//! Stable Access diagnostic codes.
//!
//! `00xx`: package and parts; `01xx`: coverage; `02xx`: tables; `03xx`: queries;
//! `04xx`: relationships; `05xx`: objects and their metadata; `06xx`: forms and their assembly;
//! `07xx`: the target database; `08xx`: comparison of a package with the engine's inventory.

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
/// A shared picture name or relationship could not be resolved.
pub const SHARED_PICTURE: DiagnosticCode = DiagnosticCode::from_static("ACC0508");
/// The package has no navigation pane part to check for modules without parts.
pub const NAVIGATION_PANE_MISSING: DiagnosticCode = DiagnosticCode::from_static("ACC0509");
/// The pane shape was not fully read or diagnostic caps left findings for possible module rows unlisted.
pub const NAVIGATION_PANE_UNCHECKED: DiagnosticCode = DiagnosticCode::from_static("ACC0510");
/// A control's kind or picture is refused; it is a residue item with a slot.
pub const REFUSED_CONTROL: DiagnosticCode = DiagnosticCode::from_static("ACC0601");
/// An expression is outside the subset, or does arithmetic on exact numbers that is not admitted.
pub const EXPRESSION_NOT_ADMITTED: DiagnosticCode = DiagnosticCode::from_static("ACC0602");
/// A macro is off the closed list and goes to the finishing step.
pub const MACRO_OFF_LIST: DiagnosticCode = DiagnosticCode::from_static("ACC0603");
/// A form allows writes on a source the rule makes read only; it is drawn read only.
pub const WRITES_ON_READ_ONLY_SOURCE: DiagnosticCode = DiagnosticCode::from_static("ACC0604");
/// A subform is not linked by fields.
pub const SUBFORM_NOT_LINKED: DiagnosticCode = DiagnosticCode::from_static("ACC0605");
/// A base default was used for an absent or unsupported property value.
pub const BASE_DEFAULT_USED: DiagnosticCode = DiagnosticCode::from_static("ACC0606");
/// A colour has no usable stored colour or theme index.
pub const THEME_COLOUR_UNRESOLVED: DiagnosticCode = DiagnosticCode::from_static("ACC0607");
/// A form's record source or a control's row source is not admitted.
pub const REFUSED_FORM_SOURCE: DiagnosticCode = DiagnosticCode::from_static("ACC0608");
/// A plain control source does not name a field in its record source.
pub const UNRESOLVED_CONTROL_FIELD: DiagnosticCode = DiagnosticCode::from_static("ACC0609");
/// An engine metadata entry was skipped.
pub const SKIPPED_ENGINE_METADATA: DiagnosticCode = DiagnosticCode::from_static("ACC0610");
/// A form reaches a source the engine did not read.
pub const UNREAD_FORM_SOURCE: DiagnosticCode = DiagnosticCode::from_static("ACC0611");
/// The forms source record is incomplete or does not match the package.
pub const FORM_SOURCE_RECORD: DiagnosticCode = DiagnosticCode::from_static("ACC0612");
/// The selected table cannot supply a generated datasheet.
pub const DATASHEET_SOURCE: DiagnosticCode = DiagnosticCode::from_static("ACC0620");
/// The selected key or field cannot be projected in a generated datasheet.
pub const DATASHEET_PROJECTION: DiagnosticCode = DiagnosticCode::from_static("ACC0621");
/// The selected table exceeds the fixture datasheet's row limit.
pub const DATASHEET_LIMIT: DiagnosticCode = DiagnosticCode::from_static("ACC0622");
/// The selected table lacks matching row evidence.
pub const DATASHEET_PROOF: DiagnosticCode = DiagnosticCode::from_static("ACC0623");
/// A calculation falls outside the supported Short Text subset or disagrees with the exported value.
pub const SQL_CALCULATED_FIELD: DiagnosticCode = DiagnosticCode::from_static("ACC0701");
/// A complex field cannot be carried as a complete SQL child table.
pub const SQL_COMPLEX_FIELD: DiagnosticCode = DiagnosticCode::from_static("ACC0702");
/// A field has no target column or no canonical representation.
pub const SQL_UNMAPPED_FIELD: DiagnosticCode = DiagnosticCode::from_static("ACC0703");
/// The exporter supplied no rows file for an otherwise admissible table.
pub const SQL_NO_ROWS: DiagnosticCode = DiagnosticCode::from_static("ACC0704");
/// The target database cannot store a non-finite value.
pub const SQL_NON_FINITE: DiagnosticCode = DiagnosticCode::from_static("ACC0705");
/// The exporter rounded a date value the target cannot carry exactly.
pub const SQL_SUBMILLISECOND: DiagnosticCode = DiagnosticCode::from_static("ACC0706");
/// The target database cannot keep the name.
pub const SQL_NAME: DiagnosticCode = DiagnosticCode::from_static("ACC0707");
/// The primary key is not admissible in the target database.
pub const SQL_PRIMARY_KEY: DiagnosticCode = DiagnosticCode::from_static("ACC0708");
/// A row contains a value its column cannot hold.
pub const SQL_COLUMN_VALUE: DiagnosticCode = DiagnosticCode::from_static("ACC0709");
/// The written rows could not be proved against the bundle.
pub const SQL_ROW_PROOF: DiagnosticCode = DiagnosticCode::from_static("ACC0710");
/// The object is not a described SELECT.
pub const SQL_QUERY_KIND: DiagnosticCode = DiagnosticCode::from_static("ACC0711");
/// The query has no exported result.
pub const SQL_QUERY_NO_RESULT: DiagnosticCode = DiagnosticCode::from_static("ACC0712");
/// The query may require a parameter or a control value.
pub const SQL_QUERY_PARAMETER: DiagnosticCode = DiagnosticCode::from_static("ACC0713");
/// The query's source is external, unsupported, or unavailable.
pub const SQL_QUERY_SOURCE: DiagnosticCode = DiagnosticCode::from_static("ACC0714");
/// The query uses a clause or saved filter the translator cannot carry, or lacks a template part.
pub const SQL_QUERY_SYNTAX: DiagnosticCode = DiagnosticCode::from_static("ACC0715");
/// A projection expression, expanded star, or field type is outside the supported subset.
pub const SQL_QUERY_PROJECTION: DiagnosticCode = DiagnosticCode::from_static("ACC0716");
/// A name is unusable or the projected schema differs from the export.
pub const SQL_QUERY_SCHEMA: DiagnosticCode = DiagnosticCode::from_static("ACC0717");
/// Query proof failed; all query views are withheld.
pub const SQL_QUERY_PROOF: DiagnosticCode = DiagnosticCode::from_static("ACC0718");
/// A query view does not preserve the saved or statement sort.
pub const SQL_QUERY_ORDER: DiagnosticCode = DiagnosticCode::from_static("ACC0719");
/// The engine lists a hidden object absent from the package.
pub const HIDDEN_ENGINE_OBJECT: DiagnosticCode = DiagnosticCode::from_static("ACC0801");
/// The engine supplies a field type the package does not state.
pub const ENGINE_FIELD_TYPE: DiagnosticCode = DiagnosticCode::from_static("ACC0803");
/// The engine lists an index for a relationship absent from the package.
pub const ENGINE_RELATIONSHIP_INDEX: DiagnosticCode = DiagnosticCode::from_static("ACC0805");
/// An unexplained package and engine inventory difference.
pub const INVENTORY_DIFFERENCE: DiagnosticCode = DiagnosticCode::from_static("ACC0806");
/// The engine found non-finite values.
pub const NON_FINITE_VALUE: DiagnosticCode = DiagnosticCode::from_static("ACC0811");
/// The engine rounded finer date values to milliseconds.
pub const FINER_THAN_MILLISECOND: DiagnosticCode = DiagnosticCode::from_static("ACC0812");
/// A table has no exported rows.
pub const TABLE_ROWS_NOT_EXPORTED: DiagnosticCode = DiagnosticCode::from_static("ACC0813");
/// A query has no exported result.
pub const QUERY_NOT_RUN: DiagnosticCode = DiagnosticCode::from_static("ACC0814");
/// The engine failed to read an object's description or rows.
pub const ENGINE_READ_FAILED: DiagnosticCode = DiagnosticCode::from_static("ACC0815");
/// The exporter predates the reader's known version.
pub const OLDER_EXPORTER: DiagnosticCode = DiagnosticCode::from_static("ACC0816");
/// An indexed attachment part was missing or damaged.
pub const DAMAGED_ATTACHMENT_PART: DiagnosticCode = DiagnosticCode::from_static("ACC0817");
