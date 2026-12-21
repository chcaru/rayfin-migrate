//! The typed contents of an Access template package. Names are from metadata, not part names.

use rfm_ir::coverage::Coverage;
use serde::ser::SerializeStruct;
use serde::{Serialize, Serializer};

use crate::model::XmlCoverage;
use rfm_bounded::budget::{Budget, Kept, KeptMap, Spent};

pub use crate::model::{
    Control, ControlDefault, DataMacro, Design, DesignProperty, Event, EventHandler, EventOwner,
    ExternalSource, Field, GroupLevel, HeldAs, Index, IndexField, Inventory, InventoryCounts,
    InventoryEntry, InventoryKind, InventoryRead, LinkedTable, Macro, MacroArgument, MacroStep,
    Module, NamedObject, NavigationPane, NotRead, Query, QueryColumn, QueryDesign, QueryJoin,
    QueryOrder, Relationship, RelationshipField, Report, Resource, ResourceMediaType, Section,
    SqlSource, Table, UnknownObjectType,
};

// Write the fixed fields of the flattened types as structs, not maps. The retention
// gate can then distinguish a field name from a key supplied by a file.
impl Design {
    fn field_count(&self) -> usize {
        7 + usize::from(self.record_source.is_some())
            + usize::from(self.caption.is_some())
            + usize::from(!self.properties.is_empty())
    }

    fn write_fields<S: SerializeStruct>(&self, out: &mut S) -> Result<(), S::Error> {
        let Self {
            name,
            record_source,
            caption,
            has_code,
            control_defaults,
            sections,
            controls,
            events,
            external_source,
            properties,
            document: _,
        } = self;
        out.serialize_field("name", name)?;
        if let Some(value) = record_source {
            out.serialize_field("recordSource", value)?;
        }
        if let Some(value) = caption {
            out.serialize_field("caption", value)?;
        }
        out.serialize_field("hasCode", has_code)?;
        out.serialize_field("controlDefaults", control_defaults)?;
        out.serialize_field("sections", sections)?;
        out.serialize_field("controls", controls)?;
        out.serialize_field("events", events)?;
        out.serialize_field("externalSource", external_source)?;
        if !properties.is_empty() {
            out.serialize_field("properties", properties)?;
        }
        Ok(())
    }
}

impl Serialize for Design {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut out = serializer.serialize_struct("Design", self.field_count())?;
        self.write_fields(&mut out)?;
        out.end()
    }
}

impl Serialize for Report {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let Self {
            design,
            group_levels,
        } = self;
        let mut out = serializer.serialize_struct("Report", design.field_count() + 1)?;
        design.write_fields(&mut out)?;
        out.serialize_field("groupLevels", group_levels)?;
        out.end()
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
enum HandlerTag {
    Code,
    EmbeddedMacro,
    Expression,
    Macro,
}

impl EventHandler {
    fn field_count(&self) -> usize {
        match self {
            Self::Code => 1,
            Self::EmbeddedMacro { steps, .. } if !steps.is_empty() => 3,
            _ => 2,
        }
    }

    fn write_fields<S: SerializeStruct>(&self, out: &mut S) -> Result<(), S::Error> {
        match self {
            Self::Code => out.serialize_field("handler", &HandlerTag::Code),
            Self::EmbeddedMacro { actions, steps } => {
                out.serialize_field("handler", &HandlerTag::EmbeddedMacro)?;
                out.serialize_field("actions", actions)?;
                if !steps.is_empty() {
                    out.serialize_field("steps", steps)?;
                }
                Ok(())
            }
            Self::Expression { expression } => {
                out.serialize_field("handler", &HandlerTag::Expression)?;
                out.serialize_field("expression", expression)
            }
            Self::Macro { name } => {
                out.serialize_field("handler", &HandlerTag::Macro)?;
                out.serialize_field("macro", name)
            }
        }
    }
}

impl Serialize for EventHandler {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut out = serializer.serialize_struct("EventHandler", self.field_count())?;
        self.write_fields(&mut out)?;
        out.end()
    }
}

impl Serialize for Event {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let Self { on, event, handler } = self;
        let mut out = serializer.serialize_struct(
            "Event",
            usize::from(on.is_some()) + 1 + handler.field_count(),
        )?;
        if let Some(on) = on {
            out.serialize_field("on", on)?;
        }
        out.serialize_field("event", event)?;
        handler.write_fields(&mut out)?;
        out.end()
    }
}

impl Serialize for XmlCoverage {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let Coverage {
            elements,
            attributes,
            ignored,
            generic_elements,
            unhandled_elements,
            unhandled_attributes,
            ignored_attributes,
        } = &self.coverage;
        let mut out = serializer.serialize_struct("XmlCoverage", 8)?;
        out.serialize_field("parts", &self.parts)?;
        out.serialize_field("elements", elements)?;
        out.serialize_field("attributes", attributes)?;
        out.serialize_field("ignored", ignored)?;
        out.serialize_field("genericElements", generic_elements)?;
        out.serialize_field("unhandledElements", unhandled_elements)?;
        out.serialize_field("unhandledAttributes", unhandled_attributes)?;
        out.serialize_field("ignoredAttributes", ignored_attributes)?;
        out.end()
    }
}

impl Inventory {
    /// Finds a resolved shared picture by ordinal, case-insensitive name.
    #[must_use]
    pub fn picture(&self, name: &str) -> Option<&Resource> {
        crate::resources::find(&self.resources, &crate::resources::case_key(name))
    }

    pub(crate) fn finish(&mut self, budget: &Budget) -> Result<(), Spent> {
        let mut not_read = KeptMap::default();
        let tables = finish_entries(
            budget,
            &mut self.tables,
            |x| &x.name,
            InventoryKind::Tables,
            &mut not_read,
        )?;
        sort_named(budget, &mut self.relationships, |x| &x.name)?;
        let queries = finish_entries(
            budget,
            &mut self.queries,
            |x| &x.name,
            InventoryKind::Queries,
            &mut not_read,
        )?;
        let forms = finish_entries(
            budget,
            &mut self.forms,
            |x| &x.name,
            InventoryKind::Forms,
            &mut not_read,
        )?;
        let reports = finish_entries(
            budget,
            &mut self.reports,
            |x| &x.design.name,
            InventoryKind::Reports,
            &mut not_read,
        )?;
        let macros = finish_entries(
            budget,
            &mut self.macros,
            |x| &x.name,
            InventoryKind::Macros,
            &mut not_read,
        )?;
        let modules = finish_entries(
            budget,
            &mut self.modules,
            |x| &x.name,
            InventoryKind::Modules,
            &mut not_read,
        )?;
        let linked_tables = finish_entries(
            budget,
            &mut self.linked_tables,
            |x| &x.name,
            InventoryKind::LinkedTables,
            &mut not_read,
        )?;
        let data_macros = finish_entries(
            budget,
            &mut self.data_macros,
            |x| &x.table,
            InventoryKind::DataMacros,
            &mut not_read,
        )?;
        sort_named(budget, &mut self.navigation_pane.named_with_no_part, |x| {
            &x.name
        })?;
        sort_named(
            budget,
            &mut self.navigation_pane.type_codes_not_known,
            |x| &x.name,
        )?;

        let mut counts = InventoryCounts {
            tables,
            linked_tables,
            data_macros,
            queries,
            forms,
            reports,
            macros,
            modules,
            relationships: self.relationships.len(),
            not_read,
            ..InventoryCounts::default()
        };
        for table in self.tables[..tables]
            .iter()
            .filter_map(InventoryEntry::as_read)
        {
            budget.step(1)?;
            counts.fields += table.fields.len();
            counts.indexes += table.indexes.len();
            if let Some(rows) = table.rows {
                counts.tables_with_rows += 1;
                counts.rows += rows;
            }
        }
        for table in self.linked_tables[..linked_tables]
            .iter()
            .filter_map(InventoryEntry::as_read)
        {
            budget.step(1)?;
            counts.add_source(table.external_source);
        }
        for query in self.queries[..queries]
            .iter()
            .filter_map(InventoryEntry::as_read)
        {
            budget.step(1)?;
            counts.add_source(query.external_source);
            counts.queries_sql_in_package += usize::from(query.held_as == HeldAs::Sql);
        }
        counts.queries_sql_from_engine = counts.queries - counts.queries_sql_in_package;
        for design in self.forms[..forms]
            .iter()
            .filter_map(InventoryEntry::as_read)
            .chain(
                self.reports[..reports]
                    .iter()
                    .filter_map(InventoryEntry::as_read)
                    .map(|report| &report.design),
            )
        {
            budget.step(1)?;
            counts.add_source(design.external_source);
            counts.controls += design.controls.len();
            counts.event_handlers += design.events.len();
            for event in &design.events {
                budget.step(1)?;
                counts.embedded_macros +=
                    usize::from(matches!(event.handler, EventHandler::EmbeddedMacro { .. }));
            }
        }
        self.counts = counts;
        Ok(())
    }
}

fn finish_entries<T>(
    budget: &Budget,
    items: &mut [InventoryEntry<T>],
    name: impl Fn(&T) -> &Kept,
    kind: InventoryKind,
    not_read: &mut KeptMap<InventoryKind, usize>,
) -> Result<usize, Spent> {
    use std::cmp::Ordering::{Greater, Less};

    budget.sorting(
        items
            .iter()
            .map(|item| item.as_read().map_or(0, |item| name(item).len())),
    )?;
    items.sort_by(|left, right| match (left, right) {
        (InventoryEntry::Read(a), InventoryEntry::Read(b)) => name(a).cmp(name(b)),
        (InventoryEntry::Read(_), InventoryEntry::NotRead(_)) => Less,
        (InventoryEntry::NotRead(_), InventoryEntry::Read(_)) => Greater,
        (InventoryEntry::NotRead(a), InventoryEntry::NotRead(b)) => a.position.cmp(&b.position),
    });
    budget.step(items.len() as u64)?;
    let read = items.partition_point(|item| matches!(item, InventoryEntry::Read(_)));
    if read != items.len() {
        budget.insert(not_read, kind, items.len() - read)?;
    }
    Ok(read)
}

fn sort_named<T>(
    budget: &Budget,
    items: &mut [T],
    name: impl Fn(&T) -> &Kept,
) -> Result<(), Spent> {
    budget.sorting(items.iter().map(|item| name(item).len()))?;
    items.sort_by(|a, b| name(a).cmp(name(b)));
    Ok(())
}

impl InventoryCounts {
    fn add_source(&mut self, source: ExternalSource) {
        self.reads_external_source += usize::from(source == ExternalSource::External);
        self.external_source_undecided += usize::from(source == ExternalSource::Undecided);
    }

    pub(crate) fn replace_source(&mut self, before: ExternalSource, after: ExternalSource) {
        if before != after {
            let mut removed = Self::default();
            removed.add_source(before);
            self.reads_external_source -= removed.reads_external_source;
            self.external_source_undecided -= removed.external_source_undecided;
            self.add_source(after);
        }
    }
}

impl ExternalSource {
    pub(crate) fn combine(self, other: Self) -> Self {
        match (self, other) {
            (Self::External, _) | (_, Self::External) => Self::External,
            (Self::Undecided, _) | (_, Self::Undecided) => Self::Undecided,
            (Self::Local, Self::Local) => Self::Local,
        }
    }
}
