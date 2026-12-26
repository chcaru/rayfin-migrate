use std::cell::RefCell;

use rfm_bounded::budget::{Budget, KeptMap, Spent};
use rfm_ir::data_app::{
    AccessType, Entity, EntityField, EntityKind, FormExpr, OrderTerm, Permissions, RecordSource,
    WriteTarget,
};
use rfm_ir::{Diagnostic, Diagnostics, NodeId, Severity};

use super::defaults::Properties;
use super::locality::{SourceUse, starts_with_word};
use super::{AssemblyError, Build, Site, Sources, ViewSource, expression, output_id, projection};
use crate::inventory::{
    Design, Field, IndexField, Inventory, InventoryEntry, Query, QueryDesign, Table,
};
use crate::working::{BTreeMap, Box, String, Vec};
use crate::{codes, kind};

const SOURCE_ORDER: &str = "rfm_source_order";

#[derive(Clone, Copy)]
pub(super) enum Source<'a> {
    Table(&'a Table),
    Query(&'a Query),
    Rows { name: &'a str, text: &'a str },
}

impl Source<'_> {
    fn id(self, budget: &Budget) -> Result<NodeId, Spent> {
        match self {
            Self::Table(table) => output_id(budget, kind::TABLE, table.name.as_str()),
            Self::Query(query) => output_id(budget, kind::QUERY, query.name.as_str()),
            Self::Rows { name, .. } => output_id(budget, kind::ROWSOURCE, name),
        }
    }
}

pub(super) struct Entities<'a> {
    budget: &'a Budget,
    inventory: &'a Inventory,
    sources: &'a Sources,
    output: BTreeMap<String, Entity>,
    projected_fields: RefCell<KeptMap<(*const Query, String), FieldProof>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FieldProof {
    Missing,
    Unique,
    Unproved,
}

impl FieldProof {
    fn combine(self, other: Self) -> Self {
        match (self, other) {
            (Self::Missing, proof) | (proof, Self::Missing) => proof,
            _ => Self::Unproved,
        }
    }
}

impl<'a> Entities<'a> {
    pub(super) fn new(budget: &'a Budget, inventory: &'a Inventory, sources: &'a Sources) -> Self {
        Self {
            budget,
            inventory,
            sources,
            output: BTreeMap::new(),
            projected_fields: RefCell::default(),
        }
    }

    pub(super) fn finish(self) -> Result<Vec<Entity>, Spent> {
        self.budget.output_records::<Entity>(self.output.len())?;
        Ok(self.output.into_values().collect())
    }

    pub(super) fn table(&self, name: &str) -> Option<&'a Table> {
        self.budget.step(self.inventory.tables.len() as u64).ok()?;
        projection::find(
            self.budget,
            self.inventory
                .tables
                .iter()
                .filter_map(InventoryEntry::as_read),
            name,
            |table| table.name.as_str(),
        )
    }

    pub(super) fn source(&self, name: &str) -> Option<Source<'a>> {
        self.budget.work(name.len()).ok()?;
        let name = unbracket(name.trim());
        self.table(name).map(Source::Table).or_else(|| {
            self.budget.step(self.inventory.queries.len() as u64).ok()?;
            projection::find(
                self.budget,
                self.inventory
                    .queries
                    .iter()
                    .filter_map(InventoryEntry::as_read),
                name,
                |query| query.name.as_str(),
            )
            .map(Source::Query)
        })
    }

    fn view(&self, id: impl AsRef<str>) -> Option<&'a ViewSource> {
        let id = id.as_ref();
        self.budget
            .ordered_probe(self.sources.views.len(), id.len())
            .ok()?;
        self.sources.views.get(id).or_else(|| {
            let key = projection::folded(self.budget, id).ok()?;
            for (id, view) in self
                .budget
                .visits(&self.sources.views)
                .map_while(Result::ok)
            {
                if projection::folded(self.budget, id).ok()? == key {
                    return Some(view);
                }
            }
            None
        })
    }

    pub(super) fn field(&self, entity: &str, name: &str) -> Option<&EntityField> {
        self.budget
            .ordered_probe(self.output.len(), entity.len())
            .ok()?;
        let entity = self.output.get(entity)?;
        let found = projection::find(self.budget, &entity.fields, name, |field| &field.name)?;
        (entity.source_order.as_ref() != Some(&found.name)).then_some(found)
    }

    pub(super) fn unread(&self, id: &str) -> bool {
        matches!(self.view(id), Some(ViewSource::NotJudged(..)))
    }

    pub(super) fn field_design(&self, form: &Design, field: &str) -> Option<&'a Field> {
        let source = self.source(form.record_source.as_ref()?.as_str())?;
        match source {
            Source::Table(table) => projection::find(self.budget, &table.fields, field, |field| {
                field.name.as_str()
            }),
            Source::Query(query) => {
                let design = query.design.as_ref()?;
                let mut one = None;
                for input in self.budget.visits(&design.inputs) {
                    if let Some(table) = self.table(input.ok()?.as_str())
                        && let Some(field) = projected_field(self.budget, design, table, field)
                    {
                        if one.is_some() {
                            return None;
                        }
                        one = Some(field);
                    }
                }
                one
            }
            Source::Rows { .. } => None,
        }
    }

    pub(super) fn has_source_field(&self, form: &Design, name: &str) -> bool {
        let Some(source) = form
            .record_source
            .as_ref()
            .and_then(|source| self.source(source.as_str()))
        else {
            return false;
        };
        self.source_has_field(source, name, true)
    }

    fn source_has_field(&self, source: Source<'_>, name: &str, include_generated: bool) -> bool {
        match source {
            Source::Table(table) => projection::find(self.budget, &table.fields, name, |field| {
                field.name.as_str()
            })
            .is_some(),
            _ => source
                .id(self.budget)
                .ok()
                .and_then(|id| self.view(&id))
                .is_some_and(|view| {
                    matches!(view, ViewSource::Read { columns, .. }
                    if projection::find(self.budget, columns, name, |field| &field.name)
                        .is_some_and(|field| include_generated || !field.generated_for_aggregate))
                }),
        }
    }

    pub(super) fn filter_field(
        &self,
        query: &Query,
        design: &QueryDesign,
        qualifier: Option<&str>,
        field: &str,
    ) -> Result<Option<&'a str>, Spent> {
        let budget = self.budget;
        let inputs = || design.inputs.iter().map(|name| name.as_str());
        if self
            .unique_input_field(inputs(), qualifier, Some(field))?
            .is_none()
        {
            return Ok(None);
        }
        let node = Source::Query(query).id(budget)?;
        let Some(ViewSource::Read { columns, .. }) = self.view(&node) else {
            return Ok(None);
        };
        for column in budget.visits(&design.columns) {
            let column = column?;
            let expression = column.expression.as_str();
            budget.work(expression.len())?;
            let Some((input, projected)) = identifier(expression) else {
                continue;
            };
            let wildcard = projected == "*";
            if !wildcard && projection::same(budget, projected, field) != Some(true) {
                continue;
            }
            let input = if wildcard || (input.is_none() && qualifier.is_some()) {
                let Some(input) = self.unique_input_field(inputs(), input, Some(field))? else {
                    continue;
                };
                Some(input)
            } else {
                input
            };
            if qualifier.is_some_and(|wanted| {
                !input.is_some_and(|input| projection::same(budget, input, wanted) == Some(true))
            }) {
                continue;
            }
            let output = column
                .alias
                .as_ref()
                .map_or(if wildcard { field } else { projected }, |alias| {
                    alias.as_str()
                });
            budget.step(columns.len() as u64)?;
            if let Some(column) = projection::find(
                budget,
                columns
                    .iter()
                    .filter(|column| !column.generated_for_aggregate),
                output,
                |column| &column.name,
            ) {
                return Ok(Some(&column.name));
            }
        }
        Ok(None)
    }

    pub(super) fn unique_input_field<'d>(
        &self,
        inputs: impl IntoIterator<Item = &'d str>,
        qualifier: Option<&str>,
        field: Option<&str>,
    ) -> Result<Option<&'d str>, Spent> {
        let mut one = None;
        for input in self.budget.visits(inputs) {
            let input = unbracket(input?.trim());
            if qualifier
                .is_some_and(|name| projection::same(self.budget, input, name) != Some(true))
            {
                continue;
            }
            if self.source(input).is_some_and(|source| {
                field.is_none_or(|field| self.source_has_field(source, field, false))
            }) && one.replace(input).is_some()
            {
                return Ok(None);
            }
        }
        self.budget.check()?;
        Ok(one)
    }

    // The dependency walk has already proved these inputs local and checked depth and cycles.
    pub(super) fn proven_input_field<'d>(
        &self,
        inputs: impl IntoIterator<Item = &'d str>,
        qualifier: Option<&str>,
        field: Option<&str>,
    ) -> Result<bool, Spent> {
        Ok(self.input_field_proof(inputs, qualifier, field)? == FieldProof::Unique)
    }

    fn input_field_proof<'d>(
        &self,
        inputs: impl IntoIterator<Item = &'d str>,
        qualifier: Option<&str>,
        field: Option<&str>,
    ) -> Result<FieldProof, Spent> {
        let mut proof = FieldProof::Missing;
        for input in self.budget.visits(inputs) {
            let input = unbracket(input?.trim());
            if qualifier
                .is_some_and(|name| projection::same(self.budget, input, name) != Some(true))
            {
                continue;
            }
            let found = match (self.source(input), field) {
                (Some(_), None) => FieldProof::Unique,
                (Some(Source::Query(query)), Some(field)) => {
                    self.query_field_proof(query, field)?
                }
                (Some(source), Some(field)) if self.source_has_field(source, field, false) => {
                    FieldProof::Unique
                }
                (Some(Source::Table(_)), Some(_)) => FieldProof::Missing,
                _ => FieldProof::Unproved,
            };
            proof = proof.combine(found);
            if proof == FieldProof::Unproved {
                break;
            }
        }
        self.budget.check()?;
        Ok(proof)
    }

    fn query_field_proof(&self, query: &Query, name: &str) -> Result<FieldProof, Spent> {
        let budget = self.budget;
        let id = Source::Query(query).id(budget)?;
        if let Some(ViewSource::Read { columns, .. }) = self.view(&id) {
            let exists = projection::find(
                budget,
                columns
                    .iter()
                    .filter(|column| !column.generated_for_aggregate),
                name,
                |column| &column.name,
            )
            .is_some();
            budget.check()?;
            return Ok(if exists {
                FieldProof::Unique
            } else {
                FieldProof::Missing
            });
        }
        let Some(design) = &query.design else {
            return Ok(FieldProof::Unproved);
        };
        let key = (std::ptr::from_ref(query), projection::folded(budget, name)?);
        let width = size_of::<*const Query>() + key.1.len();
        {
            let memo = self.projected_fields.borrow();
            budget.ordered_probe(memo.len(), width)?;
            if let Some(&answer) = memo.get(&key) {
                return Ok(answer);
            }
        }
        let mut answer = FieldProof::Missing;
        for column in budget.visits(&design.columns) {
            let column = column?;
            let inputs = || design.inputs.iter().map(|name| name.as_str());
            let found = if let Some(alias) = &column.alias {
                if projection::same(budget, alias.as_str(), name) == Some(true) {
                    FieldProof::Unique
                } else {
                    FieldProof::Missing
                }
            } else {
                let expression = column.expression.as_str();
                budget.work(expression.len())?;
                match identifier(expression) {
                    Some((input, "*")) => self.input_field_proof(inputs(), input, Some(name))?,
                    Some((input, field)) if projection::same(budget, field, name) == Some(true) => {
                        self.input_field_proof(inputs(), input, Some(field))?
                    }
                    _ => FieldProof::Missing,
                }
            };
            answer = answer.combine(found);
            if answer == FieldProof::Unproved {
                break;
            }
        }
        budget.charge_text(key.1.len())?;
        let mut memo = self.projected_fields.borrow_mut();
        budget.ordered_probe(memo.len(), width)?;
        budget.insert(&mut memo, key, answer)?;
        Ok(answer)
    }

    pub(super) fn read(
        &mut self,
        source: Source<'_>,
        diagnostics: &mut Diagnostics,
    ) -> Result<(String, Vec<OrderTerm>), AssemblyError> {
        let budget = self.budget;
        let node = source.id(budget)?;
        let id = budget.own(node.as_str())?;
        budget.ordered_probe(self.output.len(), id.len())?;
        let view = self.view(&node);
        let order = match source {
            Source::Query(Query {
                design: Some(design),
                ..
            }) => design_order(budget, design, &id)?,
            Source::Table(_) => Vec::new(),
            _ => match view {
                Some(ViewSource::Read { order, .. }) => {
                    budget.output_records::<OrderTerm>(order.len())?;
                    order
                        .iter()
                        .map(|term| {
                            Ok(OrderTerm {
                                field: budget.own(&term.field)?,
                                descending: term.descending,
                            })
                        })
                        .collect::<Result<_, Spent>>()?
                }
                _ => Vec::new(),
            },
        };
        if !self.output.contains_key(&id) {
            budget.output_records::<(String, Entity)>(1)?;
            let entity = match source {
                Source::Table(table) => self.table_entity(node, table, diagnostics)?,
                _ => {
                    let mut fields: Vec<_> = match view {
                        Some(ViewSource::Read { columns, .. }) => {
                            budget.output_records::<EntityField>(columns.len())?;
                            columns
                                .iter()
                                .map(|field| {
                                    Ok(EntityField {
                                        name: budget.own(&field.name)?,
                                        access_type: field.access_type.clone(),
                                        exact: field.exact,
                                        server_filled: false,
                                        required: false,
                                        default: None,
                                        computed: None,
                                    })
                                })
                                .collect::<Result<_, Spent>>()?
                        }
                        #[expect(clippy::disallowed_methods, reason = "budgeted diagnostic")]
                        Some(ViewSource::NotJudged(reason, error)) => {
                            let error = error.map_or_else(String::new, |n| format!(" (error {n})"));
                            let message = format!("{reason}{error}, so its fields are not known.");
                            budget.output_records::<Diagnostic>(1)?;
                            budget.charge_text(node.as_str().len() + message.len())?;
                            let warning = Diagnostic::warning(codes::UNREAD_FORM_SOURCE, message);
                            diagnostics.push(warning.with_node(node.clone()));
                            Vec::new()
                        }
                        None => {
                            return Err(AssemblyError::Unsupported(format!(
                                "missing engine source {node}"
                            )));
                        }
                    };
                    let source_order = if matches!(source, Source::Query(_))
                        && let Some(ViewSource::Read { columns, .. }) = view
                        && order.iter().any(|term| {
                            budget.step(columns.len() as u64).is_ok()
                                && projection::find(
                                    budget,
                                    columns
                                        .iter()
                                        .filter(|field| !field.generated_for_aggregate),
                                    &term.field,
                                    |field| &field.name,
                                )
                                .is_none()
                        }) {
                        budget.check()?;
                        if projection::find(budget, &fields, SOURCE_ORDER, |field| &field.name)
                            .is_some()
                        {
                            return Err(AssemblyError::Unsupported(format!(
                                "{id}: source-order column {SOURCE_ORDER} collides with a query field"
                            )));
                        }
                        budget.output_records::<EntityField>(1)?;
                        fields.push(EntityField {
                            name: budget.own(SOURCE_ORDER)?,
                            access_type: AccessType::LargeNumber,
                            server_filled: true,
                            required: true,
                            default: None,
                            exact: true,
                            computed: None,
                        });
                        Some(budget.own(SOURCE_ORDER)?)
                    } else {
                        None
                    };
                    Entity {
                        id: budget.own(&id)?,
                        source: node,
                        source_text: match source {
                            Source::Rows { text, .. } => {
                                budget.work(text.len())?;
                                text.split_ascii_whitespace()
                                    .next()
                                    .filter(|word| word.eq_ignore_ascii_case("SELECT"))
                                    .map(|_| budget.own(text))
                                    .transpose()?
                            }
                            _ => None,
                        },
                        source_order,
                        kind: EntityKind::View,
                        key: Vec::new(),
                        row_version: None,
                        fields,
                    }
                }
            };
            self.output.insert(budget.own(&id)?, entity);
        }
        let order = if let Some(field) = &self.output[&id].source_order {
            budget.output_records::<OrderTerm>(1)?;
            Vec::from([OrderTerm {
                field: budget.own(field)?,
                descending: false,
            }])
        } else {
            order
        };
        Ok((id, order))
    }

    fn table_entity(
        &self,
        source: NodeId,
        table: &Table,
        diagnostics: &mut Diagnostics,
    ) -> Result<Entity, AssemblyError> {
        let budget = self.budget;
        let id = budget.own(source.as_str())?;
        budget.ordered_probe(self.sources.row_versions.len(), id.len())?;
        let row_version = self
            .sources
            .row_versions
            .get(&id)
            .map(|version| budget.own(version))
            .transpose()?;
        budget.output_records::<EntityField>(table.fields.len())?;
        let fields = table
            .fields
            .iter()
            .map(|field| {
                let field_type = self.field_type(table, field).ok_or_else(|| {
                    AssemblyError::Unsupported(format!(
                        "no type for {}.{}",
                        table.name.as_str(),
                        field.name.as_str()
                    ))
                })?;
                let props = Properties::new(budget, &field.properties);
                let stored_default = props.get("DefaultValue");
                let default = stored_default.and_then(|text| expression::literal(budget, text));
                if stored_default.is_some() && default.is_none() {
                    report_field_default(budget, diagnostics, &source, field.name.as_str())?;
                }
                Ok(EntityField {
                    name: budget.own(field.name.as_str())?,
                    exact: is_exact(&field_type),
                    access_type: field_type,
                    server_filled: field.auto_number || field.expression.is_some(),
                    required: field.required,
                    default,
                    computed: None,
                })
            })
            .collect::<Result<_, AssemblyError>>()?;
        Ok(Entity {
            id,
            source,
            source_text: None,
            source_order: None,
            kind: EntityKind::Table,
            key: primary_key(budget, table)
                .unwrap_or_default()
                .iter()
                .map(|field| {
                    budget.output_records::<String>(1)?;
                    budget.own(field.name.as_str())
                })
                .collect::<Result<_, Spent>>()?,
            row_version,
            fields,
        })
    }

    pub(super) fn field_type(&self, table: &Table, field: &Field) -> Option<AccessType> {
        table_type(self.budget, field).or_else(|| {
            if field.access_type.is_some() || field.sql_type.is_some() {
                return None;
            }
            let tables = &self.sources.table_types_from_engine;
            self.budget
                .ordered_probe(tables.len(), table.name.as_str().len())
                .ok()?;
            let fields = tables.get(table.name.as_str())?;
            self.budget
                .ordered_probe(fields.len(), field.name.as_str().len())
                .ok()?;
            fields.get(field.name.as_str()).cloned()
        })
    }

    pub(super) fn write_table(&self, source: Source<'a>) -> Option<&'a Table> {
        match source {
            Source::Table(table) => Some(table),
            Source::Query(query) => {
                let design = query.design.as_ref()?;
                // DISTINCT/DISTINCTROW and grouped or more complex selects are not write targets.
                if !design.group_by.is_empty()
                    || design.option.unwrap_or(0) & 0x0e != 0
                    || !(1..=2).contains(&design.inputs.len())
                    || (design.inputs.len() == 2 && design.joins.len() != 1)
                {
                    return None;
                }
                let tables: Vec<_> = design
                    .inputs
                    .iter()
                    .map(|name| self.table(name.as_str()))
                    .collect::<Option<_>>()?;
                let mut candidates = tables.into_iter().filter(|table| {
                    let keys = primary_key(self.budget, table).unwrap_or_default();
                    !keys.is_empty()
                        && keys.iter().all(|term| {
                            let name = term.name.as_str();
                            projected_field(self.budget, design, table, name).is_some_and(|field| {
                                projection::same(self.budget, field.name.as_str(), name)
                                    == Some(true)
                            })
                        })
                });
                let one = candidates.next()?;
                candidates.next().is_none().then_some(one)
            }
            Source::Rows { .. } => None,
        }
    }

    fn write(
        &mut self,
        source: Source<'a>,
        diagnostics: &mut Diagnostics,
    ) -> Result<Option<WriteTarget>, AssemblyError> {
        let Some(table) = self.write_table(source) else {
            return Ok(None);
        };
        let budget = self.budget;
        let (entity, _) = self.read(Source::Table(table), diagnostics)?;
        let source_id = source.id(budget)?;
        budget.ordered_probe(self.output.len(), source_id.as_str().len())?;
        let mut fields = Vec::new();
        for field in budget.visits(&self.output[source_id.as_str()].fields) {
            let field = field?;
            let eligible = !field.server_filled
                && match source {
                    Source::Query(query) => query.design.as_ref().is_some_and(|design| {
                        projected_field(budget, design, table, &field.name).is_some_and(
                            |physical| {
                                !physical.auto_number
                                    && physical.expression.is_none()
                                    && projection::same(budget, physical.name.as_str(), &field.name)
                                        == Some(true)
                            },
                        )
                    }),
                    _ => true,
                };
            if eligible {
                budget.output_records::<String>(1)?;
                fields.push(budget.own(&field.name)?);
            }
        }
        Ok(Some(WriteTarget { entity, fields }))
    }

    pub(super) fn add_computed(
        &mut self,
        entity: &str,
        column: &str,
        expr: FormExpr,
        control: &NodeId,
    ) -> Result<(), AssemblyError> {
        let budget = self.budget;
        budget.ordered_probe(self.output.len(), entity.len())?;
        let node = &self.output[entity].source;
        let marked = matches!(self.view(node), Some(ViewSource::Read { columns, .. })
        if {
            budget.step(columns.len() as u64)?;
            projection::find(budget, columns.iter().filter(|field| field.generated_for_aggregate),
                column, |field| &field.name).is_some()
        });
        let key = projection::folded(budget, column)?;
        let field = self.output.get_mut(entity).and_then(|entity| {
            for field in budget.visits(&mut entity.fields) {
                let field = field.ok()?;
                if projection::folded(budget, &field.name).ok()? == key {
                    return Some(field);
                }
            }
            None
        });
        let Some(field) = field else {
            return Err(AssemblyError::Unsupported(format!(
                "missing aggregate column {column:?} for {control}"
            )));
        };
        if !marked
            || field
                .computed
                .as_ref()
                .is_some_and(|existing| existing != &expr)
        {
            return Err(AssemblyError::Unsupported(format!(
                "aggregate column {column:?} collides with a field for {control}"
            )));
        }
        field.computed = Some(expr);
        Ok(())
    }
}

fn design_order(
    budget: &Budget,
    design: &QueryDesign,
    id: &str,
) -> Result<Vec<OrderTerm>, AssemblyError> {
    budget.output_records::<OrderTerm>(design.order.len())?;
    design
        .order
        .iter()
        .map(|term| {
            let expression = term.expression.as_str();
            budget.work(expression.len())?;
            let name = identifier(expression)
                .map(|(_, name)| name)
                .ok_or_else(|| {
                    AssemblyError::Unsupported(format!("{id} orders by an unsupported expression"))
                })?;
            let output = projection::find(budget, &design.columns, expression, |column| {
                column.expression.as_str()
            })
            .and_then(|column| column.alias.as_ref())
            .map_or(name, |alias| alias.as_str());
            Ok(OrderTerm {
                field: budget.own(output)?,
                descending: term.descending,
            })
        })
        .collect()
}

impl Build<'_> {
    pub(super) fn record_source(
        &mut self,
        form: &Design,
        site: &Site<'_>,
        permissions: &Permissions,
    ) -> Result<Option<RecordSource>, AssemblyError> {
        let Some(name) = &form.record_source else {
            return Ok(None);
        };
        let name = name.as_str();
        let Some(source) = self.entities.source(name) else {
            self.budget.work(name.len())?;
            if starts_with_word(name, "SELECT") || starts_with_word(name, "PARAMETERS") {
                self.source_filter(
                    form,
                    SourceUse::Record("inline SQL"),
                    Source::Rows {
                        name: "",
                        text: name,
                    },
                )?;
            } else if self.linked_source(name)? {
                return Err(self.source_refusal(
                    form,
                    SourceUse::Record(name),
                    "external source",
                )?);
            }
            return Err(AssemblyError::Unsupported(format!(
                "unsupported record source for {}",
                site.node,
            )));
        };
        let filter = self.source_filter(form, SourceUse::Record(name), source)?;
        let (read, order) = self.entities.read(source, &mut self.diagnostics)?;
        let write = self.entities.write(source, &mut self.diagnostics)?;
        if write.is_none() && (permissions.edits || permissions.additions || permissions.deletions)
        {
            site.report(
                &mut self.diagnostics,
                codes::WRITES_ON_READ_ONLY_SOURCE,
                Severity::Warning,
                "The record source has no write target.".into(),
            );
        }
        Ok(Some(RecordSource {
            read,
            order,
            filter,
            write,
        }))
    }
}

#[expect(
    clippy::disallowed_methods,
    reason = "budgeted forms diagnostic for a table field"
)]
fn report_field_default(
    budget: &Budget,
    diagnostics: &mut Diagnostics,
    source: &NodeId,
    field: &str,
) -> Result<(), Spent> {
    const MESSAGE: &str = "DefaultValue is not a supported literal; no initial value is emitted.";
    budget.output_records::<Diagnostic>(1)?;
    budget.charge_text(
        source
            .as_str()
            .len()
            .saturating_add(field.len().saturating_mul(3))
            .saturating_add(MESSAGE.len() + 16),
    )?;
    diagnostics.push(
        Diagnostic::info(codes::BASE_DEFAULT_USED, MESSAGE)
            .with_node(source.child(kind::FIELD, field)),
    );
    Ok(())
}

pub(super) fn primary_key<'a>(budget: &Budget, table: &'a Table) -> Option<&'a [IndexField]> {
    budget
        .visits(&table.indexes)
        .map_while(Result::ok)
        .find(|index| index.primary)
        .map(|index| &index.fields[..])
}

pub(super) fn unbracket(text: &str) -> &str {
    text.strip_prefix('[')
        .and_then(|text| text.strip_suffix(']'))
        .unwrap_or(text)
}

pub(super) fn identifier(text: &str) -> Option<(Option<&str>, &str)> {
    fn part(text: &str) -> Option<(&str, &str)> {
        let text = text.trim_start();
        if let Some(text) = text.strip_prefix('[') {
            let (name, rest) = text.split_once(']')?;
            return (!name.is_empty()).then_some((name, rest));
        }
        if let Some(rest) = text.strip_prefix('*') {
            return Some(("*", rest));
        }
        let end = text
            .find(|c: char| !c.is_alphanumeric() && c != '_')
            .unwrap_or(text.len());
        (end != 0).then(|| text.split_at(end))
    }
    let (first, rest) = part(text)?;
    if let Some(rest) = rest.trim_start().strip_prefix(['.', '!']) {
        let (second, rest) = part(rest)?;
        rest.trim().is_empty().then_some((Some(first), second))
    } else {
        rest.trim().is_empty().then_some((None, first))
    }
}

fn projected_field<'a>(
    budget: &Budget,
    design: &QueryDesign,
    table: &'a Table,
    output: &str,
) -> Option<&'a Field> {
    for column in budget.visits(&design.columns) {
        let column = column.ok()?;
        let expression = column.expression.as_str();
        budget.work(expression.len()).ok()?;
        let Some((input, name)) = identifier(expression) else {
            continue;
        };
        if match input {
            None => design.inputs.len() != 1,
            Some(name) => !projection::same(budget, name, table.name.as_str())?,
        } {
            continue;
        }
        let alias = column.alias.as_ref().map_or(name, |alias| alias.as_str());
        if name != "*" && !projection::same(budget, alias, output)? {
            continue;
        }
        let original = if name == "*" { output } else { name };
        if let Some(field) =
            projection::find(budget, &table.fields, original, |field| field.name.as_str())
        {
            return Some(field);
        }
    }
    None
}

pub(super) fn is_exact(access_type: &AccessType) -> bool {
    match access_type {
        AccessType::Currency | AccessType::Decimal { .. } | AccessType::LargeNumber => true,
        AccessType::Calculated { result } => is_exact(result),
        _ => false,
    }
}

#[expect(
    clippy::disallowed_methods,
    reason = "checked conversion of field digits for forms output"
)]
fn table_type(budget: &Budget, field: &Field) -> Option<AccessType> {
    let properties = Properties::new(budget, &field.properties);
    let access_type = if field.hyperlink {
        AccessType::Hyperlink
    } else {
        match field.access_type.as_ref()?.as_str() {
            "yesno" => AccessType::YesNo,
            "byte" => AccessType::Byte,
            "integer" => AccessType::Integer,
            "longinteger" => AccessType::LongInteger,
            "autonumber" => AccessType::AutoNumber,
            "guid" | "replicationid" => AccessType::ReplicationId,
            "bigint" | "largenumber" => AccessType::LargeNumber,
            "single" => AccessType::Single,
            "double" => AccessType::Double,
            "currency" => AccessType::Currency,
            "decimal" | "numeric" => AccessType::Decimal {
                precision: u8::try_from(field.total_digits?).ok()?,
                scale: u8::try_from(field.fraction_digits?).ok()?,
            },
            "datetime" => AccessType::DateTime,
            "datetimeextended" => AccessType::DateTimeExtended,
            "text" => AccessType::ShortText {
                size: u16::try_from(field.max_length?).ok()?,
            },
            "memo" => AccessType::LongText {
                rich: properties.flag("TextFormat", false).unwrap_or(false),
            },
            "oleobject" => AccessType::OleObject,
            "attachment" => AccessType::Attachment,
            "complex" if !field.sub_fields.is_empty() => AccessType::MultiValued,
            _ => return None,
        }
    };
    Some(if field.expression.is_some() {
        budget.output_records::<AccessType>(1).ok()?;
        AccessType::Calculated {
            result: Box::new(access_type),
        }
    } else {
        access_type
    })
}
