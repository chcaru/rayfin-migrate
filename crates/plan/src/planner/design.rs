//! The physical design of one data source: which model columns exist (copies of staged
//! columns and derived columns), their names and definitions, and the model table's name.
//!
//! A column is added once per definition: asking again for the same expression returns the
//! existing column. Names are made unique case-insensitively, as both engines compare them.

use std::collections::{BTreeMap, BTreeSet};

use rfm_ir::NodeId;
use rfm_ir::plan::{
    ColumnDefinition, ColumnRef, ExprNode, Lookup, ModelColumn, ModelTable, PhysicalDesign,
    Relationship, RowFilter, ScalarType, SemiJoin, TypedExpr,
};
use rfm_ir::semantic::SemanticModel;

use super::naming::{LookupNames, ReservedNames};
use crate::expr::field_label;
use crate::names::{BoundRelationship, SourceBinding, slug, table_label};

/// The physical design of one data source, while planning.
#[derive(Debug, Clone)]
pub(super) struct Design {
    pub(super) datasource: String,
    /// The relation of the staged table the model table copies.
    pub(super) relation: String,
    pub(super) table: String,
    pub(super) source_table: String,
    pub(super) delta_table: String,
    pub(super) columns: Vec<ModelColumn>,
    /// Staged Delta name → readable label, for copies.
    pub(super) labels: BTreeMap<String, String>,
    /// Every Delta name of the staged table, so derived names never collide with a copy.
    pub(super) staged_names: BTreeSet<String>,
    /// The data source filters the derive step applies, sorted by filter id.
    pub(super) row_filters: Vec<RowFilter>,
    /// The semi joins the derive step applies (only under a deviation), sorted.
    pub(super) semi_joins: Vec<SemiJoin>,
    /// Lookups read by this table's derived columns, sorted by lookup name.
    pub(super) lookups: Vec<Lookup>,
    /// The relationships whose many side is this table (rule R1), sorted.
    pub(super) relationships: Vec<Relationship>,
    /// The names decided from the model for derived columns (`naming.rs`).
    pub(super) naming: super::naming::Naming,
    /// Names already defined by the planned worksheets sharing this design.
    pub(super) reserved_derived_names: ReservedNames,
}

impl Design {
    pub(super) fn new(
        model: &SemanticModel,
        datasource: &str,
        binding: &SourceBinding,
    ) -> Option<Self> {
        let [bound] = binding.tables.as_slice() else {
            return None;
        };
        let caption = model
            .datasources
            .iter()
            .find(|d| d.name == datasource)
            .and_then(|d| d.caption.as_deref());
        // A logical table of a relationship model is named by its own caption, as Tableau's
        // data pane shows it; a data source of one table by the data source's caption; unless
        // another data source's table has that name.
        let table = bound
            .model_table
            .clone()
            .unwrap_or_else(|| table_label(bound, caption));
        let mut labels = BTreeMap::new();
        let mut staged_names = BTreeSet::new();
        for (name, column) in &binding.fields {
            if column.relation != bound.relation {
                continue;
            }
            staged_names.insert(column.delta_name.to_ascii_lowercase());
            let label = model
                .fields
                .iter()
                .find(|f| f.datasource == datasource && f.name == *name)
                .map_or_else(|| unbracket(name), field_label);
            labels.entry(column.delta_name.clone()).or_insert(label);
        }
        Some(Self {
            naming: super::naming::Naming::default(),
            reserved_derived_names: ReservedNames::default(),
            datasource: datasource.to_owned(),
            relation: bound.relation.clone(),
            table,
            source_table: bound.delta_table.clone(),
            delta_table: bound.model_delta(),
            columns: Vec::new(),
            labels,
            staged_names,
            row_filters: Vec::new(),
            semi_joins: Vec::new(),
            lookups: Vec::new(),
            relationships: Vec::new(),
        })
    }

    pub(super) fn column_ref(&self, name: &str) -> ColumnRef {
        ColumnRef {
            table: self.table.clone(),
            column: name.to_owned(),
        }
    }

    /// Whether adding a column computing `expr` would name a new derived column from the model
    /// (a column not yet in the design, neither a copy nor a constant), so that its name must
    /// be decided first ([`Naming::decide`](super::naming::Naming::decide)).
    pub(super) fn needs_name(&self, expr: &TypedExpr) -> bool {
        self.naming.names(expr)
            && !self.columns.iter().any(
                |c| matches!(&c.definition, ColumnDefinition::Derived { expr: e } if e == expr),
            )
    }

    /// The model column computing `expr`, added when no column computes it yet.
    pub(super) fn column(
        &mut self,
        expr: &TypedExpr,
        label: &str,
        represents: &[&NodeId],
    ) -> ColumnRef {
        let definition = match &expr.node {
            ExprNode::Source { column } => ColumnDefinition::Copy {
                column: column.clone(),
            },
            _ => ColumnDefinition::Derived { expr: expr.clone() },
        };
        self.add(definition, expr.value_type, label, represents)
    }

    /// The integer key column standing for `column` in a relationship (rule R1): the number
    /// of its value among the distinct values of `key` in the staged table `table`.
    pub(super) fn key_column(
        &mut self,
        column: &str,
        table: &str,
        key: &str,
        label: &str,
    ) -> ColumnRef {
        let definition = ColumnDefinition::Key {
            column: column.to_owned(),
            table: table.to_owned(),
            key: key.to_owned(),
        };
        self.add(definition, ScalarType::Integer, label, &[])
    }

    /// The integer key column standing for the values `parts` of a relationship's key of
    /// several parts or of a calculation (rule R2.11): the number of their combination among
    /// the distinct combinations of `keys` in the staged table `table`.
    pub(super) fn computed_key_column(
        &mut self,
        parts: Vec<TypedExpr>,
        table: &str,
        keys: Vec<String>,
        label: &str,
    ) -> ColumnRef {
        let definition = ColumnDefinition::ComputedKey {
            parts,
            table: table.to_owned(),
            keys,
        };
        self.add(definition, ScalarType::Integer, label, &[])
    }

    /// The rank column ordering the staged text column `column` as `collation` does
    /// ([`ColumnDefinition::Rank`]): named after the column, `<column>__rank` in Delta; with
    /// `aliases`, a rank of the text Tableau shows, `<column> (alias rank)` and
    /// `<column>__alias_rank`.
    pub(super) fn rank_column(
        &mut self,
        column: &str,
        collation: &str,
        aliases: BTreeMap<String, String>,
    ) -> ColumnRef {
        let caption = self
            .labels
            .get(column)
            .cloned()
            .unwrap_or_else(|| column.to_owned());
        let label = if aliases.is_empty() {
            format!("{caption} (rank)")
        } else {
            format!("{caption} (alias rank)")
        };
        let definition = ColumnDefinition::Rank {
            column: column.to_owned(),
            table: self.source_table.clone(),
            collation: collation.to_owned(),
            aliases,
        };
        self.add(definition, ScalarType::Integer, &label, &[])
    }

    /// The hidden column of the staged time stamp `column`'s exact microseconds
    /// ([`ColumnDefinition::Microseconds`]): named after the column, `<column>__us` in Delta.
    pub(super) fn microseconds_column(&mut self, column: &str) -> ColumnRef {
        let label = format!(
            "{} (microseconds)",
            self.labels
                .get(column)
                .cloned()
                .unwrap_or_else(|| column.to_owned())
        );
        let definition = ColumnDefinition::Microseconds {
            column: column.to_owned(),
        };
        self.add(definition, ScalarType::Integer, &label, &[])
    }

    /// The model column with `definition`, added when no column has it yet.
    pub(super) fn add(
        &mut self,
        definition: ColumnDefinition,
        value_type: ScalarType,
        label: &str,
        represents: &[&NodeId],
    ) -> ColumnRef {
        self.insert(definition, value_type, label, false, represents)
    }

    /// The model column with `definition`, added under `name` when no column has it yet: a
    /// column another design of the same worksheet added, with its name decided there, and
    /// moved to this one ([`Naming`](super::naming::Naming) decides names per design, in the
    /// state of the worksheet that primed it, which here may be another worksheet's).
    pub(super) fn adopt(
        &mut self,
        definition: ColumnDefinition,
        value_type: ScalarType,
        name: &str,
        represents: &[&NodeId],
    ) -> ColumnRef {
        self.insert(definition, value_type, name, true, represents)
    }

    pub(super) fn adopt_lookup(&mut self, column: ModelColumn, name: &str) -> ColumnRef {
        let represents: Vec<_> = column.represents.iter().collect();
        self.adopt_late(column.definition, column.value_type, name, &represents)
    }

    pub(super) fn late_column(&mut self, expr: &TypedExpr, name: &str) -> ColumnRef {
        self.adopt_late(
            ColumnDefinition::Derived { expr: expr.clone() },
            expr.value_type,
            name,
            &[],
        )
    }

    fn adopt_late(
        &mut self,
        definition: ColumnDefinition,
        value_type: ScalarType,
        name: &str,
        represents: &[&NodeId],
    ) -> ColumnRef {
        let lookup_names = LookupNames::current();
        let label = if matches!(lookup_names, LookupNames::Collect) {
            "__rfm_lookup_draft"
        } else {
            name
        };
        let reservations = lookup_names.for_design(self);
        let previous = std::mem::replace(&mut self.reserved_derived_names, reservations);
        let adopted = self.adopt(definition, value_type, label, represents);
        self.reserved_derived_names = previous;
        adopted
    }

    fn insert(
        &mut self,
        definition: ColumnDefinition,
        value_type: ScalarType,
        label: &str,
        decided: bool,
        represents: &[&NodeId],
    ) -> ColumnRef {
        if let Some(existing) = self.columns.iter_mut().find(|c| c.definition == definition) {
            for id in represents {
                if !existing.represents.contains(id) {
                    existing.represents.push((*id).clone());
                }
            }
            existing.represents.sort();
            return ColumnRef {
                table: self.table.clone(),
                column: existing.name.clone(),
            };
        }
        let label = if decided {
            label.to_owned()
        } else {
            self.naming
                .name(&definition)
                .unwrap_or_else(|| label.to_owned())
        };
        let label = label.as_str();
        let (label, delta_name) = match &definition {
            ColumnDefinition::Copy { column } => (
                self.labels
                    .get(column)
                    .cloned()
                    .unwrap_or_else(|| label.to_owned()),
                column.clone(),
            ),
            ColumnDefinition::Derived { .. }
            | ColumnDefinition::Key { .. }
            | ColumnDefinition::ComputedKey { .. }
            | ColumnDefinition::Rank { .. }
            | ColumnDefinition::Microseconds { .. }
            | ColumnDefinition::Geocode { .. } => {
                let mut base = match &definition {
                    ColumnDefinition::Rank {
                        column, aliases, ..
                    } if !aliases.is_empty() => format!("{column}__alias_rank"),
                    ColumnDefinition::Rank { column, .. } => format!("{column}__rank"),
                    ColumnDefinition::Microseconds { column } => format!("{column}__us"),
                    _ => slug(label),
                };
                if base.is_empty() || base.starts_with(|c: char| c.is_ascii_digit()) {
                    base = format!("c_{base}");
                }
                let taken: BTreeSet<String> = self
                    .columns
                    .iter()
                    .map(|c| c.delta_name.to_ascii_lowercase())
                    .chain(self.staged_names.iter().cloned())
                    .collect();
                let delta = unique(&base, |n| taken.contains(&n.to_ascii_lowercase()), "_");
                (label.to_owned(), delta)
            }
        };
        let label = clean_name(&label, "Column");
        let name = unique(
            &label,
            |n| {
                self.name_taken(n)
                    || (matches!(&definition, ColumnDefinition::Derived { .. })
                        && self.reserved_derived_names.contains(n))
            },
            " ",
        );
        let mut represents: Vec<NodeId> = represents.iter().map(|id| (*id).clone()).collect();
        represents.sort();
        represents.dedup();
        self.columns.push(ModelColumn {
            name: name.clone(),
            finishing: false,
            delta_name,
            value_type,
            definition,
            represents,
        });
        self.column_ref(&name)
    }

    pub(super) fn name_taken(&self, name: &str) -> bool {
        self.columns
            .iter()
            .any(|c| c.name.eq_ignore_ascii_case(name))
            || self.table.eq_ignore_ascii_case(name)
            || crate::dax::is_reserved_column(name)
    }

    /// The key of the design among a plan's designs: the data source and the relation.
    pub(super) fn key(&self) -> (String, String) {
        (self.datasource.clone(), self.relation.clone())
    }

    /// Keeps only the rows that match a row of each table related to this one (the deviation
    /// [`Deviation::RelationshipAsInnerJoin`](super::options::Deviation)), across the
    /// relationships on one field.
    pub(super) fn join_related(&mut self, relationships: &[BoundRelationship]) {
        for r in relationships {
            for (own, other) in [(&r.first, &r.second), (&r.second, &r.first)] {
                if own.relation != self.relation {
                    continue;
                }
                let (Some((_, column)), Some((_, key))) = (own.single(), other.single()) else {
                    continue;
                };
                let join = SemiJoin {
                    column: column.to_owned(),
                    table: other.delta_table.clone(),
                    key: key.to_owned(),
                };
                if !self.semi_joins.contains(&join) {
                    self.semi_joins.push(join);
                }
            }
        }
        self.semi_joins.sort();
    }

    pub(super) fn finish(self) -> PhysicalDesign {
        let mut columns = self.columns;
        columns.sort_by(|a, b| {
            let rank = |c: &ModelColumn| {
                u8::from(matches!(
                    c.definition,
                    ColumnDefinition::Derived { .. }
                        | ColumnDefinition::Key { .. }
                        | ColumnDefinition::ComputedKey { .. }
                        | ColumnDefinition::Rank { .. }
                        | ColumnDefinition::Microseconds { .. }
                        | ColumnDefinition::Geocode { .. }
                ))
            };
            rank(a).cmp(&rank(b)).then_with(|| a.name.cmp(&b.name))
        });
        PhysicalDesign {
            datasource: self.datasource,
            tables: vec![ModelTable {
                name: self.table,
                source_table: self.source_table,
                delta_table: self.delta_table,
                columns,
                row_filters: self.row_filters,
                semi_joins: self.semi_joins,
                lookups: self.lookups,
            }],
            relationships: self.relationships,
        }
    }
}

/// `base`, or `base` with a counter appended, whichever is first not taken.
pub(super) fn unique(base: &str, taken: impl Fn(&str) -> bool, separator: &str) -> String {
    if !taken(base) {
        return base.to_owned();
    }
    let mut n = 2usize;
    loop {
        let candidate = if separator == " " {
            format!("{base} ({n})")
        } else {
            format!("{base}{separator}{n}")
        };
        if !taken(&candidate) {
            return candidate;
        }
        n += 1;
    }
}

pub(super) use crate::names::clean_name;

pub(super) fn unbracket(name: &str) -> String {
    name.strip_prefix('[')
        .and_then(|n| n.strip_suffix(']'))
        .unwrap_or(name)
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::planner::result::name_collision;
    use rfm_ir::plan::{BinaryOperator, LodValue, Measure, QueryPlan};

    fn design() -> Design {
        Design {
            datasource: "Synthetic".to_owned(),
            relation: "Fact".to_owned(),
            table: "Fact".to_owned(),
            source_table: "fact".to_owned(),
            delta_table: "fact_model".to_owned(),
            columns: Vec::new(),
            labels: BTreeMap::new(),
            staged_names: BTreeSet::new(),
            row_filters: Vec::new(),
            semi_joins: Vec::new(),
            lookups: Vec::new(),
            relationships: Vec::new(),
            naming: Default::default(),
            reserved_derived_names: Default::default(),
        }
    }

    fn query(measure: &str, lod: Option<&str>) -> QueryPlan {
        let mut query: QueryPlan = serde_json::from_value(serde_json::json!({
            "table": "Fact",
            "rowExistence": {"rule": "rows", "column": "@rows"},
            "result": []
        }))
        .unwrap();
        let body = TypedExpr {
            value_type: ScalarType::Integer,
            nullable: false,
            node: ExprNode::Literal {
                value: rfm_ir::plan::Literal::Integer { value: 1 },
            },
        };
        query.measures.push(Measure {
            name: measure.to_owned(),
            instance: NodeId::root(rfm_ir::semantic::INSTANCE, "synthetic"),
            expr: body.clone(),
        });
        if let Some(name) = lod {
            query.lods.push(LodValue {
                name: name.to_owned(),
                calc: NodeId::root(rfm_ir::NodeKind::new("calc"), "synthetic"),
                kind: rfm_ir::calc::LodKind::Fixed,
                dimensions: Vec::new(),
                iterate: Vec::new(),
                realization: rfm_ir::plan::LodRealization::Query {
                    body,
                    remove: Vec::new(),
                    remove_where_filtered: Vec::new(),
                    reapply: Vec::new(),
                },
            });
        }
        query
    }

    fn cross_table_calc() -> ColumnDefinition {
        let source = |column: &str| {
            Box::new(TypedExpr {
                value_type: ScalarType::Integer,
                nullable: false,
                node: ExprNode::Source {
                    column: column.to_owned(),
                },
            })
        };
        ColumnDefinition::Derived {
            expr: TypedExpr {
                value_type: ScalarType::Integer,
                nullable: false,
                node: ExprNode::Binary {
                    op: BinaryOperator::Add,
                    left: source("local_value"),
                    right: source("__rfm_t1__remote_value"),
                },
            },
        }
    }

    #[test]
    fn free_name_when_measure_takes_caption() {
        let planned = query("cOmBiNeD", None);
        let mut design = design();
        design.reserved_derived_names = [&planned].into_iter().collect();
        let column = design.adopt(cross_table_calc(), ScalarType::Integer, "Combined", &[]);

        assert_eq!(column.column, "Combined (2)");
        assert_eq!(name_collision(&planned, &design), None);
    }

    #[test]
    fn free_name_stable_across_worksheets() {
        let first = query("Units", Some("Combined"));
        let second = query("Combined (3)", None);
        for worksheets in [[&first, &second], [&second, &first]] {
            let mut design = design();
            design.adopt(
                ColumnDefinition::Copy {
                    column: "existing".to_owned(),
                },
                ScalarType::Integer,
                "Combined (2)",
                &[],
            );
            design.reserved_derived_names = worksheets.into_iter().collect();
            let column = design.adopt(cross_table_calc(), ScalarType::Integer, "Combined", &[]);

            assert_eq!(column.column, "Combined (4)");
            assert!(
                worksheets
                    .iter()
                    .all(|q| name_collision(q, &design).is_none())
            );
        }
    }

    #[test]
    fn unique_names() {
        let taken = ["a", "a (2)"];
        assert_eq!(unique("a", |n| taken.contains(&n), " "), "a (3)");
        assert_eq!(unique("b", |n| taken.contains(&n), " "), "b");
        assert_eq!(unique("a", |n| n == "a", "_"), "a_2");
    }
}
