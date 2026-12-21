//! Access diagnostic node kinds and their identifying segments.
//!
//! | Kind | Segments |
//! |---|---|
//! | `database` | package file stem |
//! | `table` | table name |
//! | `field` | table name, field name, then one segment per nested sub-field |
//! | `index` | table name, index name |
//! | `link` | linked table name |
//! | `query` | query name |
//! | `rowsource` | form name, control name |
//! | `relationship` | relationship name |
//! | `form`, `report`, `macro`, `module` | object name |
//! | `control` | form name, control name |
//! | `object` | name of an object of unknown kind |

use rfm_ir::NodeKind;

/// The database in a template package.
pub const DATABASE: NodeKind = NodeKind::new("database");
/// A table.
pub const TABLE: NodeKind = NodeKind::new("table");
/// A table's field or sub-field.
pub const FIELD: NodeKind = NodeKind::new("field");
/// A table's index.
pub const INDEX: NodeKind = NodeKind::new("index");
/// A linked table.
pub const LINK: NodeKind = NodeKind::new("link");
/// A saved query.
pub const QUERY: NodeKind = NodeKind::new("query");
/// A list's SQL row source.
pub const ROWSOURCE: NodeKind = NodeKind::new("rowsource");
/// A relationship.
pub const RELATIONSHIP: NodeKind = NodeKind::new("relationship");
/// A form.
pub const FORM: NodeKind = NodeKind::new("form");
/// A control within a form.
pub const CONTROL: NodeKind = NodeKind::new("control");
/// A report.
pub const REPORT: NodeKind = NodeKind::new("report");
/// A macro.
pub const MACRO: NodeKind = NodeKind::new("macro");
/// A module.
pub const MODULE: NodeKind = NodeKind::new("module");
/// An object of unknown kind.
pub const OBJECT: NodeKind = NodeKind::new("object");
