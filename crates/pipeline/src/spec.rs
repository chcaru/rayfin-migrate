//! The semantic model of a plan.

use rfm_ir::plan::{ColumnDefinition, DataPlan, ScalarType};
use rfm_model::{
    Cardinality, ColumnSpec, DataType, DirectLakeSource, ModelSpec, RelationshipSpec, TableSpec,
};

/// Why a model cannot be built from a plan.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum SpecError {
    /// The plan has no model table.
    #[error("the plan has no model table")]
    Empty,
    /// Two data sources name a model table the same.
    #[error("two data sources have a model table named `{0}`")]
    DuplicateTable(String),
}

/// The model type of a plan type.
#[must_use]
pub const fn data_type(value_type: ScalarType) -> DataType {
    match value_type {
        ScalarType::Boolean => DataType::Boolean,
        ScalarType::Integer => DataType::Int64,
        ScalarType::Real => DataType::Double,
        ScalarType::String => DataType::String,
        ScalarType::Date | ScalarType::DateTime => DataType::DateTime,
    }
}

/// The display folder of a model's finishing columns.
pub const FINISHING_FOLDER: &str = "Finishing";

/// Builds the Direct Lake model of a plan: one table per model table of every physical design,
/// named as the plan names it and reading the Delta table the derive step writes; one column
/// per planned column; the planned relationships. Nothing else: no column of a staged table
/// that the plan does not use.
///
/// A plan's finishing columns ([`rfm_ir::plan::ModelColumn::finishing`]), the staged columns
/// that a blocked worksheet reads and no query does, are hidden and in the display folder
/// [`FINISHING_FOLDER`]: they are there for whoever finishes those worksheets.
///
/// # Errors
///
/// [`SpecError`] when the plan has no model table or two designs share a table name.
pub fn spec_from_plan(
    plan: &DataPlan,
    name: &str,
    culture: &str,
    source: DirectLakeSource,
) -> Result<ModelSpec, SpecError> {
    let mut tables: Vec<TableSpec> = Vec::new();
    let mut relationships = Vec::new();
    for design in &plan.designs {
        for table in &design.tables {
            if tables.iter().any(|t| t.name == table.name) {
                return Err(SpecError::DuplicateTable(table.name.clone()));
            }
            tables.push(TableSpec {
                name: table.name.clone(),
                entity_name: table.delta_table.clone(),
                schema_name: None,
                columns: table
                    .columns
                    .iter()
                    .map(|c| ColumnSpec {
                        name: c.name.clone(),
                        source_column: c.delta_name.clone(),
                        data_type: data_type(c.value_type),
                        format_string: None,
                        is_hidden: c.finishing
                            || matches!(
                                c.definition,
                                ColumnDefinition::Key { .. }
                                    | ColumnDefinition::ComputedKey { .. }
                                    | ColumnDefinition::Rank { .. }
                                    | ColumnDefinition::Microseconds { .. }
                            ),
                        sort_by_column: None,
                        display_folder: c.finishing.then(|| FINISHING_FOLDER.to_owned()),
                        data_category: None,
                    })
                    .collect(),
            });
        }
        for relationship in &design.relationships {
            relationships.push(RelationshipSpec {
                from_table: relationship.from.table.clone(),
                from_column: relationship.from.column.clone(),
                to_table: relationship.to.table.clone(),
                to_column: relationship.to.column.clone(),
                cardinality: Cardinality::ManyToOne,
            });
        }
    }
    if tables.is_empty() {
        return Err(SpecError::Empty);
    }
    Ok(ModelSpec {
        name: name.to_owned(),
        culture: culture.to_owned(),
        collation: None,
        source,
        tables,
        relationships,
    })
}
