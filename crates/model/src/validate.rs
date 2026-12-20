//! Validation of a [`ModelSpec`] before it is written.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use crate::spec::{ColumnSpec, DataType, ModelSpec};

/// One problem found in a spec.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SpecIssue {
    /// A name or text value is empty, has leading or trailing whitespace, or contains a control
    /// character (TMDL property values are single-line).
    #[error("{what} {value:?} is not allowed: {reason}")]
    InvalidText {
        /// What the value is, for example `table name`.
        what: String,
        /// The value.
        value: String,
        /// Why it is rejected.
        reason: &'static str,
    },
    /// A workspace or Lakehouse id holds characters outside `[A-Za-z0-9._-]`.
    #[error("{what} must consist of ASCII letters, digits, '.', '_' or '-'")]
    InvalidSourceId {
        /// Which id.
        what: &'static str,
    },
    /// The model has no table.
    #[error("the model has no table")]
    NoTables,
    /// A table has no column.
    #[error("table {table:?} has no column")]
    NoColumns {
        /// The table.
        table: String,
    },
    /// Two tables have the same name (names compare case-insensitively, as in the engine).
    #[error("duplicate table name {name:?}")]
    DuplicateTable {
        /// The repeated name.
        name: String,
    },
    /// Two tables read the same Delta table.
    #[error("tables {first:?} and {second:?} both read Delta table {entity:?}")]
    DuplicateEntity {
        /// The Delta table.
        entity: String,
        /// The first table.
        first: String,
        /// The second table.
        second: String,
    },
    /// Two columns of a table have the same name (case-insensitively).
    #[error("duplicate column name {name:?} in table {table:?}")]
    DuplicateColumn {
        /// The table.
        table: String,
        /// The repeated name.
        name: String,
    },
    /// Two columns of a table read the same Delta column.
    #[error("columns {first:?} and {second:?} of table {table:?} both read {source_column:?}")]
    DuplicateSourceColumn {
        /// The table.
        table: String,
        /// The Delta column.
        source_column: String,
        /// The first column.
        first: String,
        /// The second column.
        second: String,
    },
    /// A column has a type that a Direct Lake model cannot hold.
    #[error(
        "column {column:?} of table {table:?} has type {data_type:?}, which Direct Lake does not support"
    )]
    UnsupportedDataType {
        /// The table.
        table: String,
        /// The column.
        column: String,
        /// The type.
        data_type: DataType,
    },
    /// A sort-by column is missing, is the column itself, or itself sorts by another column.
    #[error("column {column:?} of table {table:?} cannot sort by {sort_by:?}: {reason}")]
    InvalidSortBy {
        /// The table.
        table: String,
        /// The column.
        column: String,
        /// The sort-by column.
        sort_by: String,
        /// Why.
        reason: &'static str,
    },
    /// A relationship names a table that does not exist.
    #[error("relationship {index} refers to missing table {table:?}")]
    MissingRelationshipTable {
        /// The position of the relationship in the spec.
        index: usize,
        /// The missing table.
        table: String,
    },
    /// A relationship names a column that does not exist.
    #[error("relationship {index} refers to missing column {column:?} of table {table:?}")]
    MissingRelationshipColumn {
        /// The position of the relationship in the spec.
        index: usize,
        /// The table.
        table: String,
        /// The missing column.
        column: String,
    },
    /// A relationship joins a table to itself.
    #[error("relationship {index} joins table {table:?} to itself")]
    SelfRelationship {
        /// The position of the relationship in the spec.
        index: usize,
        /// The table.
        table: String,
    },
    /// The two columns of a relationship have different types.
    #[error("relationship {index} joins columns of different types ({from:?} and {to:?})")]
    RelationshipTypeMismatch {
        /// The position of the relationship in the spec.
        index: usize,
        /// The type of the from column.
        from: DataType,
        /// The type of the to column.
        to: DataType,
    },
    /// A second relationship between the same pair of tables (every relationship is active,
    /// and the engine allows one active path between two tables).
    #[error("relationship {index} repeats the pair of tables {first:?} and {second:?}")]
    DuplicateRelationship {
        /// The position of the repeated relationship in the spec.
        index: usize,
        /// One table.
        first: String,
        /// The other table.
        second: String,
    },
}

/// Every problem found in a spec, in spec order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidationError {
    /// The problems, at least one.
    pub issues: Vec<SpecIssue>,
}

impl fmt::Display for ValidationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "invalid model spec:")?;
        for issue in &self.issues {
            write!(f, " {issue};")?;
        }
        Ok(())
    }
}

impl std::error::Error for ValidationError {}

fn text_issue(what: impl Into<String>, value: &str) -> Option<SpecIssue> {
    let reason = if value.is_empty() {
        "it is empty"
    } else if value.trim() != value {
        "it has leading or trailing whitespace"
    } else if value.chars().any(char::is_control) {
        "it contains a control character"
    } else {
        return None;
    };
    Some(SpecIssue::InvalidText {
        what: what.into(),
        value: value.to_owned(),
        reason,
    })
}

fn is_source_id(value: &str) -> bool {
    !value.is_empty()
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

/// The key under which the engine compares object names.
fn fold(name: &str) -> String {
    name.to_lowercase()
}

impl ModelSpec {
    /// Checks the spec and returns every problem found, in spec order.
    ///
    /// # Errors
    ///
    /// [`ValidationError`] listing at least one [`SpecIssue`].
    pub fn validate(&self) -> Result<(), ValidationError> {
        let mut issues = Vec::new();
        issues.extend(text_issue("model name", &self.name));
        issues.extend(text_issue("culture", &self.culture));
        if !is_source_id(&self.source.workspace_id) {
            issues.push(SpecIssue::InvalidSourceId {
                what: "workspace id",
            });
        }
        if !is_source_id(&self.source.lakehouse_id) {
            issues.push(SpecIssue::InvalidSourceId {
                what: "lakehouse id",
            });
        }
        if self.tables.is_empty() {
            issues.push(SpecIssue::NoTables);
        }

        // Folded table name -> columns of the first table with that name.
        let mut tables: BTreeMap<String, &[ColumnSpec]> = BTreeMap::new();
        let mut entities: BTreeMap<(Option<&str>, String), &str> = BTreeMap::new();
        for table in &self.tables {
            issues.extend(text_issue("table name", &table.name));
            issues.extend(text_issue(
                format!("Delta table of {:?}", table.name),
                &table.entity_name,
            ));
            if let Some(schema) = &table.schema_name {
                issues.extend(text_issue(format!("schema of {:?}", table.name), schema));
            }
            if tables.insert(fold(&table.name), &table.columns).is_some() {
                issues.push(SpecIssue::DuplicateTable {
                    name: table.name.clone(),
                });
            }
            let entity_key = (table.schema_name.as_deref(), fold(&table.entity_name));
            if let Some(first) = entities.insert(entity_key, &table.name) {
                issues.push(SpecIssue::DuplicateEntity {
                    entity: table.entity_name.clone(),
                    first: first.to_owned(),
                    second: table.name.clone(),
                });
            }
            if table.columns.is_empty() {
                issues.push(SpecIssue::NoColumns {
                    table: table.name.clone(),
                });
            }
            validate_columns(&table.name, &table.columns, &mut issues);
        }

        let mut pairs = BTreeSet::new();
        for (index, rel) in self.relationships.iter().enumerate() {
            let from = column_type(&tables, index, &rel.from_table, &rel.from_column);
            let to = column_type(&tables, index, &rel.to_table, &rel.to_column);
            let (from, to) = match (from, to) {
                (Ok(from), Ok(to)) => (from, to),
                (from, to) => {
                    issues.extend(from.err());
                    issues.extend(to.err());
                    continue;
                }
            };
            let (a, b) = (fold(&rel.from_table), fold(&rel.to_table));
            if a == b {
                issues.push(SpecIssue::SelfRelationship {
                    index,
                    table: rel.from_table.clone(),
                });
                continue;
            }
            if from != to {
                issues.push(SpecIssue::RelationshipTypeMismatch { index, from, to });
            }
            let pair = if a < b { (a, b) } else { (b, a) };
            if !pairs.insert(pair) {
                issues.push(SpecIssue::DuplicateRelationship {
                    index,
                    first: rel.from_table.clone(),
                    second: rel.to_table.clone(),
                });
            }
        }

        if issues.is_empty() {
            Ok(())
        } else {
            Err(ValidationError { issues })
        }
    }
}

fn validate_columns(table: &str, columns: &[ColumnSpec], issues: &mut Vec<SpecIssue>) {
    let mut names: BTreeMap<String, &ColumnSpec> = BTreeMap::new();
    let mut sources: BTreeMap<String, &str> = BTreeMap::new();
    for column in columns {
        let at = format!("{table:?}.{:?}", column.name);
        issues.extend(text_issue(
            format!("column name in {table:?}"),
            &column.name,
        ));
        issues.extend(text_issue(
            format!("source column of {at}"),
            &column.source_column,
        ));
        for (what, value) in [
            ("format string", &column.format_string),
            ("display folder", &column.display_folder),
            ("data category", &column.data_category),
        ] {
            if let Some(value) = value {
                issues.extend(text_issue(format!("{what} of {at}"), value));
            }
        }
        if names.insert(fold(&column.name), column).is_some() {
            issues.push(SpecIssue::DuplicateColumn {
                table: table.to_owned(),
                name: column.name.clone(),
            });
        }
        if let Some(first) = sources.insert(fold(&column.source_column), &column.name) {
            issues.push(SpecIssue::DuplicateSourceColumn {
                table: table.to_owned(),
                source_column: column.source_column.clone(),
                first: first.to_owned(),
                second: column.name.clone(),
            });
        }
        if column.data_type == DataType::Binary {
            issues.push(SpecIssue::UnsupportedDataType {
                table: table.to_owned(),
                column: column.name.clone(),
                data_type: column.data_type,
            });
        }
    }
    for column in columns {
        let Some(sort_by) = &column.sort_by_column else {
            continue;
        };
        let reason = match names.get(&fold(sort_by)) {
            None => Some("no such column in the table"),
            Some(_) if fold(sort_by) == fold(&column.name) => {
                Some("a column cannot sort by itself")
            }
            Some(target) if target.sort_by_column.is_some() => {
                Some("the sort-by column itself sorts by another column")
            }
            Some(_) => None,
        };
        if let Some(reason) = reason {
            issues.push(SpecIssue::InvalidSortBy {
                table: table.to_owned(),
                column: column.name.clone(),
                sort_by: sort_by.clone(),
                reason,
            });
        }
    }
}

fn column_type(
    tables: &BTreeMap<String, &[ColumnSpec]>,
    index: usize,
    table: &str,
    column: &str,
) -> Result<DataType, SpecIssue> {
    let columns = tables
        .get(&fold(table))
        .ok_or_else(|| SpecIssue::MissingRelationshipTable {
            index,
            table: table.to_owned(),
        })?;
    columns
        .iter()
        .find(|c| fold(&c.name) == fold(column))
        .map(|c| c.data_type)
        .ok_or_else(|| SpecIssue::MissingRelationshipColumn {
            index,
            table: table.to_owned(),
            column: column.to_owned(),
        })
}
