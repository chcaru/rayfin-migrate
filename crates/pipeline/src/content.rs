//! Content ids of a model: the ids that a run would give its model tables and its semantic model
//! if they were named by what is handed to Fabric rather than by the run (design: proposal 3,
//! "a model named by its content"). Measured offline by `census changed --models`; no run names
//! a model by them yet.
//!
//! - The **table set id** `t_<12 hex>` is the derive key ([`crate::freshness::derive_key`], with
//!   the seeds) of the derive notebook's input, generated with the model tables named under
//!   [`PLACEHOLDER`] rather than a model id, together with the bound tables' Delta versions.
//! - The **model id** `<table set id>_<12 hex>` adds the TMDL key of the model's definition,
//!   generated with the same placeholder for its tables and [`PLACEHOLDER`] as its name.
//!
//! Both are over the products, not over a list of inputs: whatever changes what the notebook
//! writes or what the model defines changes an id.

use std::collections::BTreeMap;

use rfm_ir::NodeId;
use rfm_ir::plan::PhysicalDesign;
use rfm_model::DirectLakeSource;

use crate::PipelineError;
use crate::freshness;
use crate::run::{derive_input_key, derive_tables, model_definition};

/// The name that stands for the model id while a content id is computed: in the model tables'
/// Delta names (`_content__<table>`), in the derive key's model id and as the model's name. It
/// starts with an underscore, so it is not a model id, a staging id or a planner's Delta name,
/// and no real name equals it or takes it as a prefix.
pub const PLACEHOLDER: &str = "_content";

/// How many hex digits of a key an id keeps.
const KEY_DIGITS: usize = 12;

/// The two content ids of a model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContentIds {
    /// The table set id, `t_<12 hex>`: names the model tables the derive writes.
    pub tables: String,
    /// The model id, `<table set id>_<12 hex>`: names the semantic model over those tables.
    pub model: String,
}

/// The content ids of the model of `designs`, whose tables are read from the staged copy
/// `staging_id` as staging run `staging_run` wrote it, with `versions` the bound tables' Delta
/// versions, and which Direct Lake reads through `source`.
///
/// `designs` may be named for any model id ([`crate::designs`]' `<model id>__<table>`) or
/// unprefixed: the prefix is replaced by [`PLACEHOLDER`], so the ids do not depend on it.
///
/// # Errors
///
/// [`PipelineError`] when no table is planned, the derive SQL cannot be generated or the model
/// cannot be defined.
pub fn content_ids(
    workbook: &NodeId,
    designs: &[PhysicalDesign],
    staging_id: &str,
    staging_run: &str,
    versions: &BTreeMap<String, u64>,
    source: DirectLakeSource,
) -> Result<ContentIds, PipelineError> {
    let designs = under_placeholder(designs);
    let (tables, seeds) = derive_tables(&designs, None)?;
    let derive = derive_input_key(staging_id, staging_run, PLACEHOLDER, &tables, &seeds);
    let mut parts: Vec<&[u8]> = vec![derive.as_bytes()];
    let versions: Vec<String> = versions.iter().map(|(t, v)| format!("{t}\t{v}")).collect();
    parts.extend(versions.iter().map(String::as_bytes));
    let tables = format!("t_{}", &freshness::digest(&parts)[..KEY_DIGITS]);
    let files = model_definition(workbook, &designs, PLACEHOLDER, source, None)?;
    let model = format!("{tables}_{}", &freshness::tmdl_key(&files)[..KEY_DIGITS]);
    Ok(ContentIds { tables, model })
}

/// `designs` with every model table's Delta name under [`PLACEHOLDER`]: a model id's prefix
/// (everything before the first `__`, which only a prefix contains) is replaced, an unprefixed
/// name gains it.
fn under_placeholder(designs: &[PhysicalDesign]) -> Vec<PhysicalDesign> {
    let mut designs = designs.to_vec();
    for table in designs.iter_mut().flat_map(|d| d.tables.iter_mut()) {
        let name = table
            .delta_table
            .split_once("__")
            .map_or(table.delta_table.as_str(), |(_, rest)| rest);
        table.delta_table = format!("{PLACEHOLDER}__{name}");
    }
    designs
}

#[cfg(test)]
mod tests {
    use rfm_ir::plan::{
        ColumnDefinition, ExprNode, Literal, ModelColumn, ModelTable, ScalarType, TypedExpr,
    };

    use super::*;
    use crate::designs::name_model_tables;

    fn column(name: &str, literal: i64) -> ModelColumn {
        ModelColumn {
            name: name.to_owned(),
            finishing: false,
            delta_name: name.to_lowercase(),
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

    fn designs(columns: Vec<ModelColumn>) -> Vec<PhysicalDesign> {
        vec![PhysicalDesign {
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
        }]
    }

    fn wb() -> NodeId {
        NodeId::parse("wb:W").unwrap()
    }

    fn source() -> DirectLakeSource {
        DirectLakeSource {
            workspace_id: "w".to_owned(),
            lakehouse_id: "l".to_owned(),
        }
    }

    fn ids(designs: &[PhysicalDesign]) -> ContentIds {
        content_ids(&wb(), designs, "s1", "run1", &BTreeMap::new(), source()).unwrap()
    }

    #[test]
    fn the_placeholder_is_no_real_name() {
        assert!(rfm_fabric::stage::validate_model_id(PLACEHOLDER).is_err());
        assert!(rfm_fabric::stage::validate_staging_id(PLACEHOLDER).is_err());
        // A real model table's Delta name starts with a model id or a staging id, so with a
        // letter: none equals a placeholder name or starts with the placeholder.
        for (staging, model, bound) in [("s1", "s1", false), ("s1", "m1", false), ("b", "b", true)]
        {
            let mut named = designs(Vec::new());
            name_model_tables(&mut named, staging, model, bound);
            let name = &named[0].tables[0].delta_table;
            assert!(!name.starts_with(PLACEHOLDER), "{name}");
            assert_ne!(name, &under_placeholder(&named)[0].tables[0].delta_table);
        }
    }

    #[test]
    fn two_prefixes_give_the_same_ids() {
        let plain = designs(vec![column("A", 1)]);
        let expected = ids(&plain);
        assert!(expected.tables.starts_with("t_") && expected.model.starts_with(&expected.tables));
        assert!(rfm_fabric::stage::validate_model_id(&expected.model).is_ok());
        for model in ["named_sample", "rs_split_sample", "m2", "s1"] {
            let mut named = plain.clone();
            name_model_tables(&mut named, "s1", model, false);
            assert_eq!(ids(&named), expected, "{model}");
        }
        let mut bound = plain.clone();
        name_model_tables(&mut bound, "s1", "s1", true);
        assert_eq!(ids(&bound), expected);
    }

    #[test]
    fn a_change_to_the_derive_input_changes_both_ids() {
        let base = ids(&designs(vec![column("A", 1)]));
        let sql = ids(&designs(vec![column("A", 2)]));
        assert_ne!(sql.tables, base.tables);
        assert_ne!(sql.model, base.model);
        let run = content_ids(
            &wb(),
            &designs(vec![column("A", 1)]),
            "s1",
            "run2",
            &BTreeMap::new(),
            source(),
        )
        .unwrap();
        assert_ne!(run.tables, base.tables);
        let versions = BTreeMap::from([("s1_orders".to_owned(), 3)]);
        let bound = content_ids(
            &wb(),
            &designs(vec![column("A", 1)]),
            "s1",
            "run1",
            &versions,
            source(),
        )
        .unwrap();
        assert_ne!(bound.tables, base.tables);
    }

    #[test]
    fn a_change_to_the_definition_alone_keeps_the_table_set() {
        let base = ids(&designs(vec![column("A", 1)]));
        // The model name of a column is the definition's, not the derive's: its Delta name
        // and expression are unchanged.
        let mut renamed = designs(vec![column("A", 1)]);
        renamed[0].tables[0].columns[0].name = "Renamed".to_owned();
        let renamed = ids(&renamed);
        assert_eq!(renamed.tables, base.tables);
        assert_ne!(renamed.model, base.model);
        let elsewhere = content_ids(
            &wb(),
            &designs(vec![column("A", 1)]),
            "s1",
            "run1",
            &BTreeMap::new(),
            DirectLakeSource {
                workspace_id: "w2".to_owned(),
                lakehouse_id: "l".to_owned(),
            },
        )
        .unwrap();
        assert_eq!(elsewhere.tables, base.tables);
        assert_ne!(elsewhere.model, base.model);
    }
}
