use std::collections::BTreeMap;

use rfm_powerbi::{
    codes,
    inventory::{Disposition, Inventory, ModelCatalog, ModelColumnRef, ModelContextKind},
};
use serde_json::{Map, Value, json};

use super::{Finding, MODEL_KINDS, Objects, State, child, identity, part};

pub(super) fn counts(objects: &[Value]) -> Map<String, Value> {
    MODEL_KINDS
        .iter()
        .map(|&kind| {
            let (mut read, mut not_read) = (0, 0);
            for object in objects.iter().filter(|object| object["kind"] == kind) {
                if object["read"].as_bool().unwrap() {
                    read += 1;
                } else {
                    not_read += 1;
                }
            }
            (
                kind.to_owned(),
                json!({"total":read + not_read,"read":read,"notRead":not_read}),
            )
        })
        .collect()
}

fn in_model(root: &str, path: &str) -> bool {
    path.strip_prefix(root)
        .is_some_and(|suffix| suffix.starts_with('/'))
}

pub(super) fn parts(out: &Inventory) -> BTreeMap<&str, Value> {
    let mut parts = BTreeMap::new();
    let Some(model) = &out.model else {
        return parts;
    };
    let root = part(&model.status.position);
    // The inventory has declaration locations and exclusions, not per-file unit
    // ledgers. A declaration gives its TMDL file's location; explicit exclusions
    // supply refused and ignored dispositions.
    for status in scopes(model).into_iter().chain(
        model
            .database
            .iter()
            .map(|db| &db.status)
            .chain(model.definition.iter().map(|definition| &definition.status)),
    ) {
        parts.insert(
            part(&status.position),
            json!({"disposition":"read","rule":null}),
        );
    }
    for exclusion in out.excluded_parts.iter() {
        let file = part(&exclusion.position);
        if !in_model(root, file) || (!file.ends_with(".tmdl") && exclusion.ignored_by.is_none()) {
            continue;
        }
        let disposition = if exclusion.ignored_by.is_some() {
            "ignored"
        } else if exclusion.refused_by == Some(codes::PART_UNAVAILABLE) {
            // An unavailable required file is evidence, not a parsed part.
            "unavailable"
        } else {
            "refused"
        };
        parts.insert(
            file,
            json!({"disposition":disposition,"rule":exclusion.ignored_by}),
        );
    }
    parts
}

impl Objects<'_> {
    pub(super) fn model(&mut self, model: &ModelCatalog) {
        let id = identity("model");
        let location = part(&model.status.position);
        let mut root_codes = self
            .findings
            .iter()
            .filter(|f| {
                f.part == location
                    || f.part.strip_prefix(location).is_some_and(|suffix| {
                        matches!(
                            suffix,
                            "/definition.pbism"
                                | "/definition/database.tmdl"
                                | "/definition/model.tmdl"
                        )
                    })
            })
            .map(|f| f.code().to_owned())
            .collect::<Vec<_>>();
        // The model row carries distinct codes; occurrences remain in diagnostics.
        root_codes.sort_unstable();
        root_codes.dedup();
        let definition = model.definition.as_ref();
        // The reader can record an attempted database part with no decoded
        // identity. Its refusal is represented by the model status and finding.
        let database = model
            .database
            .as_ref()
            .filter(|db| db.status.read || db.name.is_some() || db.compatibility_level.is_some())
            .map(|db| json!({"name":db.name,"compatibilityLevel":db.compatibility_level}));
        self.object(
            "model",
            &id,
            Some(&identity("modelBinding")),
            Some(location),
            Some(State::from_status(&model.status, root_codes)),
            json!({
                "database":database,
                "name":definition.and_then(|m| m.name.as_ref()),
                "culture":definition.and_then(|m| m.culture.as_ref()),
                "defaultMode":definition.and_then(|m| m.default_mode.as_ref())
            }),
        );
        let scopes = scopes(model);
        for table in model.tables.iter() {
            let table_id = child(&[], "table", json!(table.name));
            // The closed format represents an absent visibility flag as false.
            let data = table.name.as_ref().map_or_else(
                || json!({}),
                |_| json!({"hidden":table.hidden.unwrap_or(false)}),
            );
            self.model_object("table", &table_id, &id, &table.status, data, &scopes);
            for column in table.columns.iter() {
                // Keep the authored reference and any opaque calculated expression.
                self.model_object(
                    "column",
                    &child(&table_id, "column", json!(column.name)),
                    &table_id,
                    &column.status,
                    json!({
                        "dataType":column.data_type,"summarizeBy":column.summarize_by,
                        "dataCategory":column.data_category,"formatString":column.format_string,
                        "hidden":column.hidden.unwrap_or(false),"sortByColumn":column.sort_by_column,
                        "expression":column.expression
                    }),
                    &scopes,
                );
            }
            for measure in table.measures.iter() {
                self.model_object(
                    "modelMeasure",
                    &child(&table_id, "measure", json!(measure.name)),
                    &table_id,
                    &measure.status,
                    json!({
                        "expression":measure.expression,"dataType":measure.data_type,
                        "formatString":measure.format_string,"hidden":measure.hidden.unwrap_or(false)
                    }),
                    &scopes,
                );
            }
            for hierarchy in table.hierarchies.iter() {
                // Use the level's saved column spelling and the format's false default
                // for an omitted visibility flag.
                let levels: Vec<_> = hierarchy
                    .levels
                    .iter()
                    .map(|level| {
                        json!({
                            "name":level.name,"column":level.column.as_ref().map(|column| &column.column)
                        })
                    })
                    .collect();
                self.model_object(
                    "hierarchy",
                    &child(&table_id, "hierarchy", json!(hierarchy.name)),
                    &table_id,
                    &hierarchy.status,
                    json!({"hidden":hierarchy.hidden.unwrap_or(false),"levels":levels}),
                    &scopes,
                );
            }
            for partition in table.partitions.iter() {
                // The catalog retains the mode, not the partition's source type.
                self.model_object(
                    "partition",
                    &child(&table_id, "partition", json!(partition.name)),
                    &table_id,
                    &partition.status,
                    json!({"mode":partition.mode}),
                    &scopes,
                );
            }
        }
        for relationship in model.relationships.iter() {
            self.model_object(
                "relationship",
                &child(&[], "relationship", json!(relationship.name)),
                &id,
                &relationship.status,
                json!({
                    "fromColumn":relationship.from_column.as_ref().map(endpoint),
                    "toColumn":relationship.to_column.as_ref().map(endpoint),
                    "fromCardinality":relationship.from_cardinality,"toCardinality":relationship.to_cardinality,
                    "isActive":relationship.active,"crossFilteringBehavior":relationship.cross_filtering_behavior
                }),
                &scopes,
            );
        }
        for context in model.context.iter() {
            let (kind, key) = match context.kind {
                ModelContextKind::Role => ("role", "role"),
                // Culture IDs use the kind; TMDL locations use `cultureInfo`.
                ModelContextKind::Culture => ("culture", "culture"),
                ModelContextKind::Perspective => ("perspective", "perspective"),
                ModelContextKind::Expression => ("namedExpression", "expression"),
                ModelContextKind::DataSource => ("dataSource", "dataSource"),
            };
            // The catalog counts role filters but does not retain permission totals
            // or the data source's default property.
            let data = if context.kind == ModelContextKind::Role {
                json!({"filters":context.role_filters})
            } else {
                json!({})
            };
            self.model_object(
                kind,
                &child(&[], key, json!(context.name)),
                &id,
                &context.status,
                data,
                &scopes,
            );
        }
    }

    fn model_object(
        &mut self,
        kind: &'static str,
        id: &[Value],
        parent: &[Value],
        status: &Disposition,
        data: Value,
        scopes: &[&Disposition],
    ) {
        let location = part(&status.position);
        let codes = self.codes(location, |f| {
            owner(f, scopes).is_some_and(|owner| std::ptr::eq(owner, status))
        });
        self.object(
            kind,
            id,
            Some(parent),
            Some(location),
            Some(State::from_status(status, codes)),
            data,
        );
    }
}

fn endpoint(reference: &ModelColumnRef) -> Value {
    // The documented projection uses the saved qualifier and column without their span.
    json!({"table":reference.table,"column":reference.column})
}

fn scopes(model: &ModelCatalog) -> Vec<&Disposition> {
    let mut scopes = Vec::new();
    for table in model.tables.iter() {
        scopes.push(&table.status);
        scopes.extend(table.columns.iter().map(|column| &column.status));
        scopes.extend(table.measures.iter().map(|measure| &measure.status));
        scopes.extend(table.hierarchies.iter().map(|hierarchy| &hierarchy.status));
        scopes.extend(table.partitions.iter().map(|partition| &partition.status));
    }
    scopes.extend(
        model
            .relationships
            .iter()
            .map(|relationship| &relationship.status),
    );
    scopes.extend(model.context.iter().map(|context| &context.status));
    scopes
}

fn owner<'a>(finding: &Finding<'_>, scopes: &[&'a Disposition]) -> Option<&'a Disposition> {
    // TMDL findings have schema paths and source positions instead of named paths.
    // Use the nearest preceding declaration at the most specific matching schema path.
    scopes
        .iter()
        .copied()
        .filter(|status| {
            part(&status.position) == finding.part
                && status.position.span.start <= finding.position.span.start
                && finding
                    .pointer
                    .strip_prefix(status.position.path.as_str())
                    .is_some_and(|suffix| suffix.is_empty() || suffix.starts_with('/'))
        })
        .max_by_key(|status| (status.position.path.len(), status.position.span.start))
}
