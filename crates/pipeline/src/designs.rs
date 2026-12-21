//! The physical designs a run derives and deploys: the union of the designs of its scenarios,
//! and the Delta table names of a model id that is not its staging id.

use rfm_ir::plan::{ColumnDefinition, ModelColumn, ModelTable, PhysicalDesign};

/// Gives the model tables of a model id their Delta names. When the model id is the staging id
/// of a staged copy the planner's names (`<staged table>_model`) are kept, so that a run with
/// one id writes what it always wrote; otherwise, and always when the tables are `bound` (a
/// binding's, which the tool did not name), each becomes `<model id>__<table>_model`, so that
/// several model ids can read one copy without writing each other's tables.
///
/// Model ids and staging ids are slugs (lowercase letters, digits and single underscores, see
/// [`rfm_fabric::stage::validate_model_id`]), and staged table names are a staging id and a
/// slug joined by one underscore, so neither contains `__`. The double underscore therefore
/// occurs once, after the model id: the name decodes to its (model id, staged table) pair, so
/// distinct pairs never share a name, and no planner name (which has no `__`) is ever taken.
pub(crate) fn name_model_tables(
    designs: &mut [PhysicalDesign],
    staging_id: &str,
    model_id: &str,
    bound: bool,
) {
    if model_id == staging_id && !bound {
        return;
    }
    for table in designs.iter_mut().flat_map(|d| d.tables.iter_mut()) {
        table.delta_table = format!("{model_id}__{}", table.delta_table);
    }
}

/// The union of the physical designs of several plans of one workbook (one per scenario).
///
/// The designs of one data source agree on every column they share, because the planner names
/// and defines a column from the workbook alone; a scenario's filters can only add columns. The
/// union keeps the first design's order and inserts the columns the others add, then restores
/// the planner's column order (copies, then derived columns, each sorted by name).
///
/// The designs merged hold no finishing columns ([`ModelColumn::finishing`]): a run plans its
/// scenarios without them and adds them once, to the union (`rfm_plan::add_finishing_jointly`),
/// so that their names are decided against the model actually deployed.
///
/// # Errors
///
/// A description of the first disagreement: a model table that reads or writes other Delta
/// tables, or a column name or Delta name that two scenarios' queries define differently. A
/// run must not guess which of two definitions to deploy.
pub(crate) fn merge<'a>(
    designs: impl IntoIterator<Item = &'a [PhysicalDesign]>,
) -> Result<Vec<PhysicalDesign>, String> {
    let mut merged: Vec<PhysicalDesign> = Vec::new();
    for scenario in designs {
        for design in scenario {
            match merged
                .iter_mut()
                .find(|d| d.datasource == design.datasource)
            {
                None => merged.push(design.clone()),
                Some(into) => merge_design(into, design)?,
            }
        }
    }
    Ok(merged)
}

fn merge_design(into: &mut PhysicalDesign, from: &PhysicalDesign) -> Result<(), String> {
    for table in &from.tables {
        match into.tables.iter_mut().find(|t| t.name == table.name) {
            Some(existing) => merge_table(existing, table)?,
            None => {
                if into.tables.iter().any(|t| {
                    t.name.eq_ignore_ascii_case(&table.name)
                        || t.delta_table.eq_ignore_ascii_case(&table.delta_table)
                }) {
                    return Err(format!(
                        "the model table `{}` of `{}` clashes with another table of another \
                         scenario",
                        table.name, from.datasource
                    ));
                }
                into.tables.push(table.clone());
                into.tables.sort_by(|a, b| a.name.cmp(&b.name));
            }
        }
    }
    for relationship in &from.relationships {
        if !into.relationships.contains(relationship) {
            into.relationships.push(relationship.clone());
            into.relationships.sort();
        }
    }
    Ok(())
}

fn merge_table(into: &mut ModelTable, from: &ModelTable) -> Result<(), String> {
    if into.source_table != from.source_table || into.delta_table != from.delta_table {
        return Err(format!(
            "the model table `{}` reads or writes other Delta tables in another scenario",
            into.name
        ));
    }
    if into.row_filters != from.row_filters || into.semi_joins != from.semi_joins {
        return Err(format!(
            "the model table `{}` keeps other rows in another scenario",
            into.name
        ));
    }
    for lookup in &from.lookups {
        if let Some(existing) = into.lookups.iter_mut().find(|l| l.name == lookup.name) {
            if !existing.merge_columns(lookup) {
                return Err(format!(
                    "the lookup `{}` of `{}` is defined differently in two scenarios",
                    lookup.name, into.name
                ));
            }
        } else {
            into.lookups.push(lookup.clone());
        }
    }
    into.lookups.sort_by(|a, b| a.name.cmp(&b.name));
    let mut added = false;
    for column in &from.columns {
        let same_name = into
            .columns
            .iter_mut()
            .find(|c| c.name.eq_ignore_ascii_case(&column.name));
        match same_name {
            Some(existing) => {
                if existing.name != column.name
                    || existing.delta_name != column.delta_name
                    || existing.value_type != column.value_type
                    || existing.definition != column.definition
                {
                    return Err(format!(
                        "the column `{}` of `{}` is defined differently in two scenarios",
                        column.name, into.name
                    ));
                }
                for id in &column.represents {
                    if !existing.represents.contains(id) {
                        existing.represents.push(id.clone());
                        existing.represents.sort();
                    }
                }
            }
            None => {
                if into
                    .columns
                    .iter()
                    .any(|c| c.delta_name.eq_ignore_ascii_case(&column.delta_name))
                {
                    return Err(format!(
                        "the Delta column `{}` of `{}` is defined differently in two scenarios",
                        column.delta_name, into.name
                    ));
                }
                into.columns.push(column.clone());
                added = true;
            }
        }
    }
    if added {
        into.columns
            .sort_by(|a, b| rank(a).cmp(&rank(b)).then_with(|| a.name.cmp(&b.name)));
    }
    Ok(())
}

fn rank(column: &ModelColumn) -> u8 {
    if column.finishing {
        return 2;
    }
    u8::from(matches!(
        column.definition,
        ColumnDefinition::Derived { .. }
            | ColumnDefinition::Key { .. }
            | ColumnDefinition::ComputedKey { .. }
            | ColumnDefinition::Rank { .. }
            | ColumnDefinition::Microseconds { .. }
            | ColumnDefinition::Geocode { .. }
    ))
}

#[cfg(test)]
mod tests {
    use rfm_ir::plan::{ExprNode, Literal, ScalarType, TypedExpr};

    use super::*;

    fn copy(name: &str, delta: &str) -> ModelColumn {
        ModelColumn {
            name: name.to_owned(),
            finishing: false,
            delta_name: delta.to_owned(),
            value_type: ScalarType::String,
            definition: ColumnDefinition::Copy {
                column: delta.to_owned(),
            },
            represents: Vec::new(),
        }
    }

    fn derived(name: &str, delta: &str, literal: i64) -> ModelColumn {
        ModelColumn {
            name: name.to_owned(),
            finishing: false,
            delta_name: delta.to_owned(),
            value_type: ScalarType::Integer,
            definition: ColumnDefinition::Derived {
                expr: TypedExpr {
                    value_type: ScalarType::Integer,
                    nullable: false,
                    node: ExprNode::Literal {
                        value: Literal::Integer { value: literal },
                    },
                },
            },
            represents: Vec::new(),
        }
    }

    fn design(columns: Vec<ModelColumn>) -> PhysicalDesign {
        PhysicalDesign {
            datasource: "federated.x".to_owned(),
            tables: vec![ModelTable {
                name: "Orders".to_owned(),
                source_table: "s1_orders".to_owned(),
                delta_table: "s1_orders_model".to_owned(),
                columns,
                row_filters: Vec::new(),
                semi_joins: Vec::new(),
                lookups: Vec::new(),
            }],
            relationships: Vec::new(),
        }
    }

    #[test]
    fn one_design_is_its_own_union() {
        let one = vec![design(vec![copy("A", "a"), derived("Z", "z", 1)])];
        assert_eq!(merge([one.as_slice()]).unwrap(), one);
    }

    #[test]
    fn scenarios_add_columns_in_the_planner_order() {
        let first = vec![design(vec![copy("B", "b"), derived("Z", "z", 1)])];
        let second = vec![design(vec![
            copy("A", "a"),
            copy("B", "b"),
            derived("Y", "y", 2),
        ])];
        let merged = merge([first.as_slice(), second.as_slice()]).unwrap();
        let names: Vec<&str> = merged[0].tables[0]
            .columns
            .iter()
            .map(|c| c.name.as_str())
            .collect();
        assert_eq!(names, ["A", "B", "Y", "Z"]);
    }

    #[test]
    fn disagreeing_scenarios_are_an_error() {
        let first = vec![design(vec![derived("Z", "z", 1)])];
        for other in [
            derived("Z", "z", 2),
            derived("z", "z", 1),
            derived("Q", "Z", 1),
        ] {
            let second = vec![design(vec![other])];
            assert!(merge([first.as_slice(), second.as_slice()]).is_err());
        }
    }

    #[test]
    fn model_ids_other_than_the_staging_id_get_their_own_tables() {
        let mut same = vec![design(Vec::new())];
        name_model_tables(&mut same, "s1", "s1", false);
        assert_eq!(same[0].tables[0].delta_table, "s1_orders_model");

        // Distinct (model id, staged table) pairs never give one Delta name, and none is the
        // name of a model whose id is its staging id, even when ids are prefixes of each other
        // or a staged table looks like a model id and a table joined.
        let staged = [
            ("s1", "s1_orders"),
            ("s1", "s1_a_orders"),
            ("s1_a", "s1_a_b_orders"),
            ("a", "a_s1_orders"),
            ("m2", "m2_orders_model"),
            ("s1", "s1_s1_a_orders"),
        ];
        let models = ["s1", "s1_a", "a", "a_s1", "m", "m2", "s1_s1", "a_m1"];
        let mut seen = std::collections::BTreeMap::new();
        for (staging, table) in staged {
            for model in models.into_iter().chain([staging]) {
                let mut designs = vec![design(Vec::new())];
                designs[0].tables[0].delta_table = format!("{table}_model");
                name_model_tables(&mut designs, staging, model, false);
                let name = designs[0].tables[0].delta_table.clone();
                // The name decodes to its pair, and only the staging id's own names lack `__`.
                match name.split_once("__") {
                    None => assert_eq!(model, staging, "{name}"),
                    Some((m, rest)) => {
                        assert_ne!(model, staging, "{name}");
                        assert_eq!((m, rest), (model, format!("{table}_model").as_str()));
                    }
                }
                let previous = seen.insert(name.clone(), (model == staging, model, table));
                assert!(
                    previous.is_none_or(|p| p == (model == staging, model, table)),
                    "{name} is written by two model ids"
                );
            }
        }
    }

    #[test]
    fn a_bound_runs_model_tables_always_take_the_model_ids_prefix() {
        // A bound table is named by its owner, so the planner's `<table>_model` could be one
        // of theirs: even under the binding's own id the model id's prefix is added.
        let mut designs = vec![design(Vec::new())];
        designs[0].tables[0].delta_table = "orders_model".to_owned();
        name_model_tables(&mut designs, "b1", "b1", true);
        assert_eq!(designs[0].tables[0].delta_table, "b1__orders_model");
    }
}
