use std::collections::{BTreeMap, btree_map::Entry};

use rfm_ir::NodeId;
use serde::Serialize;

use crate::budget::Budget;
use crate::inventory::Inventory;
use crate::{Error, Text};

use super::grammar::{VALUE, group_alias, is_extra, sort_alias};
use super::owned;
use super::query::{By, Field, Ready};

/// Why an exact technical PBIR page and visual name pair could not bind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum BindingRefusal {
    /// The pair is absent or identifies a visual for which no query was produced.
    #[error("no produced query for the exact page and visual names")]
    Unbound,
    /// More than one page or more than one visual on the page declared the same name.
    #[error("the page or visual name is ambiguous")]
    Ambiguous,
}

/// Source-local correspondence from technical PBIR names to emitted query modules.
#[derive(Debug, Default)]
pub struct BindingView {
    pages: BTreeMap<Text, Option<Visuals>>,
}

type Visuals = BTreeMap<Text, Result<Option<VisualBinding>, BindingRefusal>>;

/// A produced visual with its exact PBIR identity and output query columns.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VisualBinding {
    /// PBIR page `name`.
    pub page: Text,
    /// PBIR visual `name`.
    pub visual: Text,
    /// PBIR `visualType`, not the output chart kind.
    pub visual_type: Text,
    /// Sheet referenced by the emitted dashboard zone.
    pub sheet: NodeId,
    /// Query module name referenced by the emitted sheet.
    pub query: String,
    /// Semantic projections in emitted query-field order.
    pub columns: Vec<ColumnBinding>,
}

/// A model projection identified by its table, field and use, paired with a query result column.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ColumnBinding {
    /// Result-column name, including DAX alias brackets.
    pub result_column: String,
    /// Exact model table name.
    pub table: String,
    /// Exact model field name.
    pub field: String,
    /// Projection role: group, measure, aggregate, or technical sort.
    pub role: &'static str,
    /// DAX aggregate function when the projection aggregates a model column.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub aggregate: Option<&'static str>,
}

impl BindingView {
    pub(super) fn from_inventory(inv: &Inventory, b: &Budget) -> Result<Self, Error> {
        let mut pages = BTreeMap::new();
        for page in b.visits(inv.pages.iter()) {
            let page = page?;
            let Some(name) = &page.name else { continue };
            b.reserve(128)?;
            match pages.entry(name.clone()) {
                Entry::Occupied(mut entry) => {
                    *entry.get_mut() = None;
                }
                Entry::Vacant(entry) => {
                    let mut visuals = BTreeMap::new();
                    for visual in b.visits(page.visuals.iter()) {
                        if let Some(name) = &visual?.name {
                            b.reserve(128)?;
                            match visuals.entry(name.clone()) {
                                Entry::Occupied(mut entry) => {
                                    *entry.get_mut() = Err(BindingRefusal::Ambiguous);
                                }
                                Entry::Vacant(entry) => {
                                    entry.insert(Ok(None));
                                }
                            }
                        }
                    }
                    entry.insert(Some(visuals));
                }
            }
        }
        Ok(Self { pages })
    }

    pub(super) fn bind(
        &mut self,
        mut binding: VisualBinding,
        ready: &Ready<'_>,
        b: &Budget,
    ) -> Result<(), Error> {
        if let Some(Some(visuals)) = self.pages.get_mut(&binding.page)
            && let Some(Ok(slot)) = visuals.get_mut(&binding.visual)
        {
            let mut add = |alias: &str, field: Field<'_>, role, aggregate| -> Result<(), Error> {
                b.reserve(192 + (field.table.len() + field.name.len()) as u64)?;
                binding.columns.push(ColumnBinding {
                    result_column: format!("[{alias}]"),
                    table: owned(field.table),
                    field: owned(field.name),
                    role,
                    aggregate,
                });
                Ok(())
            };
            for (i, group) in ready.groups.iter().enumerate() {
                add(&group_alias(i), group.field, "group", None)?;
            }
            let aggregate = ready.value.aggregate.map(|f| f.dax());
            add(
                VALUE,
                ready.value.field,
                if aggregate.is_some() {
                    "aggregate"
                } else {
                    "measure"
                },
                aggregate,
            )?;
            for (i, order) in ready.order.iter().enumerate() {
                if let By::Column(field) = order.by
                    && is_extra(ready, field)
                {
                    add(&sort_alias(i), field, "sort", None)?;
                }
            }
            *slot = Some(binding);
        }
        Ok(())
    }

    /// Look up the exact, case-sensitive PBIR names; no presentation or positional key is accepted.
    ///
    /// # Errors
    ///
    /// Returns [`BindingRefusal::Ambiguous`] for duplicate declared names, otherwise
    /// [`BindingRefusal::Unbound`] when no query was emitted for the pair.
    pub fn lookup(&self, page: &str, visual: &str) -> Result<&VisualBinding, BindingRefusal> {
        let page = self.pages.get(page).ok_or(BindingRefusal::Unbound)?;
        let visuals = page.as_ref().ok_or(BindingRefusal::Ambiguous)?;
        visuals
            .get(visual)
            .ok_or(BindingRefusal::Unbound)?
            .as_ref()
            .map_err(|reason| *reason)?
            .as_ref()
            .ok_or(BindingRefusal::Unbound)
    }

    /// Produced bindings in technical page and visual name order.
    /// Ambiguous page and visual names are omitted.
    pub fn iter(&self) -> impl Iterator<Item = &VisualBinding> {
        self.pages
            .values()
            .filter_map(Option::as_ref)
            .flat_map(BTreeMap::values)
            .filter_map(|entry| entry.as_ref().ok()?.as_ref())
    }
}
