use rfm_ir::{DocumentPath, NodeId, Severity};
use roxmltree::Node;

use crate::diagnose::{Reports, child_id, root_id, try_report};
use crate::inventory::{
    DesignProperty, Field, Index, IndexField, InventoryEntry, Relationship, RelationshipField,
    Table,
};
use crate::names::{decode_name, decoded_too_long, too_long};
use crate::values::Values;
use crate::working::{BTreeMap, BTreeSet, Vec};
use crate::{codes, kind, xml};
use rfm_bounded::budget::{Budget, Kept, KeptList, Spent};

pub(crate) const MAX_SUB_FIELD_DEPTH: u8 = 2;

pub(crate) fn table_element<'a, 'input>(
    budget: &Budget,
    root: Node<'a, 'input>,
) -> Result<Option<Node<'a, 'input>>, Spent> {
    for node in xml::named_children(budget, Some(root), Some(xml::XSD), "element") {
        let node = node?;
        if xml::attr(budget, node, "name")? != Some("dataroot") {
            return Ok(Some(node));
        }
    }
    Ok(None)
}

fn table_schema<'a, 'input>(
    budget: &Budget,
    root: Node<'a, 'input>,
) -> Result<Option<Node<'a, 'input>>, Spent> {
    if xml::is(root, Some(xml::XSD), "schema") {
        table_element(budget, root)
    } else {
        Ok(None)
    }
}

pub(crate) fn has_overlong_name(budget: &Budget, root: Node<'_, '_>) -> Result<bool, Spent> {
    let Some(schema) = table_schema(budget, root)? else {
        return Ok(false);
    };
    if decoded_too_long(
        budget,
        xml::attr(budget, schema, "name")?.unwrap_or_default(),
    )? || long_property_name(budget, schema, "tableProperty")?
        || long_field_name(budget, schema, 0)?
    {
        return Ok(true);
    }
    let info = xsd_path(budget, schema, ["annotation", "appinfo"])?;
    for node in xml::named_children(budget, info, Some(xml::OD), "index") {
        let node = node?;
        if too_long(
            budget,
            xml::attr(budget, node, "index-name")?.unwrap_or_default(),
        )? {
            return Ok(true);
        }
        for key in index_keys(budget, node)? {
            if decoded_too_long(budget, key?)? {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

fn long_field_name(budget: &Budget, parent: Node<'_, '_>, depth: u8) -> Result<bool, Spent> {
    for field in field_elements(budget, parent)? {
        let field = field?;
        if decoded_too_long(
            budget,
            xml::attr(budget, field, "name")?.unwrap_or_default(),
        )? || long_property_name(budget, field, "fieldProperty")?
            || (depth < MAX_SUB_FIELD_DEPTH && long_field_name(budget, field, depth + 1)?)
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn long_property_name(budget: &Budget, node: Node<'_, '_>, property: &str) -> Result<bool, Spent> {
    let info = xsd_path(budget, node, ["annotation", "appinfo"])?;
    for node in xml::named_children(budget, info, Some(xml::OD), property) {
        if too_long(
            budget,
            xml::attr(budget, node?, "name")?.unwrap_or_default(),
        )? {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(crate) fn has_overlong_relationship_name(
    budget: &Budget,
    root: Node<'_, '_>,
) -> Result<bool, Spent> {
    for row in relationship_rows(budget, root) {
        let row = row?;
        for name in [
            "szRelationship",
            "szReferencedObject",
            "szObject",
            "szReferencedColumn",
            "szColumn",
        ] {
            if xml::long_name_in_child(budget, row, name)? {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

fn relationship_rows<'b, 'a, 'input>(
    budget: &'b Budget,
    root: Node<'a, 'input>,
) -> impl Iterator<Item = Result<Node<'a, 'input>, Spent>> + use<'b, 'a, 'input> {
    xml::named_children(
        budget,
        xml::is(root, None, "dataroot").then_some(root),
        None,
        "MSysRelationships",
    )
}

pub(crate) fn read_table(
    root: Node<'_, '_>,
    name: Kept,
    id: &NodeId,
    part: &DocumentPath,
    positions: &xml::Positions<'_, '_>,
    diagnostics: &mut Reports<'_>,
) -> Result<Table, Spent> {
    let mut values = Values::new(part, id, diagnostics);
    let budget = values.budget();
    let has_schema = xml::is(root, Some(xml::XSD), "schema");
    let schema = table_schema(budget, root)?;
    if has_schema {
        let schema_name = schema
            .map(|node| xml::attr(budget, node, "name"))
            .transpose()?
            .flatten()
            .map(|name| decode_name(budget, name))
            .transpose()?;
        budget.work(schema_name.as_deref().map_or(0, str::len))?;
        if schema_name.as_deref() != Some(name.as_str()) {
            values.report(codes::OBJECT_METADATA, Severity::Warning, || {
                (
                    None,
                    Some(id.clone()),
                    "The table schema does not state the metadata name. The metadata name was used.",
                )
            })?;
        }
    }
    let fields = schema
        .map(|schema| read_fields(schema, &|| Ok(id.clone()), 0, positions, &mut values))
        .transpose()?
        .unwrap_or_default();
    let info = schema
        .map(|node| xsd_path(budget, node, ["annotation", "appinfo"]))
        .transpose()?
        .flatten();
    let mut indexes = KeptList::default();
    for index in xml::named_children(budget, info, Some(xml::OD), "index") {
        budget.push(&mut indexes, read_index(budget, index?)?)?;
    }
    Ok(Table {
        name,
        rows: None,
        fields,
        indexes,
        properties: properties(info, "tableProperty", positions, &mut values)?,
    })
}

fn read_fields(
    parent: Node<'_, '_>,
    parent_id: &dyn Fn() -> Result<NodeId, Spent>,
    depth: u8,
    positions: &xml::Positions<'_, '_>,
    values: &mut Values<'_, '_>,
) -> Result<KeptList<Field>, Spent> {
    let mut fields = KeptList::default();
    let budget = values.budget();
    for node in field_elements(budget, parent)? {
        budget.push(
            &mut fields,
            read_field(node?, parent_id, depth, positions, values)?,
        )?;
    }
    Ok(fields)
}

fn field_elements<'b, 'a, 'input>(
    budget: &'b Budget,
    parent: Node<'a, 'input>,
) -> Result<impl Iterator<Item = Result<Node<'a, 'input>, Spent>> + use<'b, 'a, 'input>, Spent> {
    let sequence = xsd_path(budget, parent, ["complexType", "sequence"])?;
    Ok(xml::named_children(
        budget,
        sequence,
        Some(xml::XSD),
        "element",
    ))
}

fn read_field(
    node: Node<'_, '_>,
    parent_id: &dyn Fn() -> Result<NodeId, Spent>,
    depth: u8,
    positions: &xml::Positions<'_, '_>,
    values: &mut Values<'_, '_>,
) -> Result<Field, Spent> {
    let budget = values.budget();
    let name = budget.keep(&decode_name(
        budget,
        xml::attr(budget, node, "name")?.unwrap_or_default(),
    )?)?;
    let id = || child_id(budget, &parent_id()?, kind::FIELD, &name);
    let od = |name| xml::attr_in(budget, node, Some(xml::OD), name);
    let attr = |name| od(name).map(nonempty);
    let access_type = attr("jetType")?;
    if access_type.is_none() {
        values.try_report(codes::NO_ACCESS_TYPE, Severity::Warning, || {
            Ok((
                Some(positions.element(budget, node)?),
                Some(id()?),
                "The field states no Access type. Its type must come from the engine.",
            ))
        })?;
    }
    let restriction = xsd_path(budget, node, ["simpleType", "restriction"])?;
    let limit = |name| -> Result<Option<u64>, Spent> {
        if let Some(restriction) = restriction
            && let Some(element) = xml::xsd_child(budget, restriction, name)?
            && let Some(value) = xml::attr(budget, element, "value")?
        {
            budget.work(value.len())?;
            return Ok(crate::number::parse_integer(value));
        }
        Ok(None)
    };
    let sub_fields = if depth < MAX_SUB_FIELD_DEPTH {
        read_fields(node, &id, depth + 1, positions, values)?
    } else {
        if field_elements(budget, node)?.next().transpose()?.is_some() {
            values.try_report(codes::SUB_FIELD_DEPTH_LIMIT, Severity::Warning, || {
                Ok((
                    Some(positions.element(budget, node)?),
                    Some(id()?),
                    "A field nests deeper than the reader follows.",
                ))
            })?;
        }
        KeptList::default()
    };
    Ok(Field {
        name,
        access_type: values.optional(access_type, "jetType")?,
        sql_type: values.optional(attr("sqlSType")?, "sqlSType")?,
        complex_type: values.optional(attr("jetComplexType")?, "jetComplexType")?,
        expression: values.optional(attr("expression")?, "expression")?,
        xsd_type: values.optional(
            match nonempty(xml::attr(budget, node, "type")?) {
                Some(type_) => Some(type_),
                None => nonempty(
                    restriction
                        .map(|element| xml::attr(budget, element, "base"))
                        .transpose()?
                        .flatten(),
                ),
            },
            "XSD type",
        )?,
        max_length: limit("maxLength")?,
        total_digits: limit("totalDigits")?,
        fraction_digits: limit("fractionDigits")?,
        required: od("nonNullable")? == Some("yes"),
        auto_number: od("autoUnique")? == Some("yes"),
        hyperlink: od("hyperlink")? == Some("yes"),
        sub_fields,
        properties: properties(
            xsd_path(budget, node, ["annotation", "appinfo"])?,
            "fieldProperty",
            positions,
            values,
        )?,
    })
}

fn xsd_path<'a, 'input>(
    budget: &Budget,
    node: Node<'a, 'input>,
    [parent, child]: [&str; 2],
) -> Result<Option<Node<'a, 'input>>, Spent> {
    match xml::xsd_child(budget, node, parent)? {
        Some(node) => xml::xsd_child(budget, node, child),
        None => Ok(None),
    }
}

fn nonempty(value: Option<&str>) -> Option<&str> {
    value.filter(|value| !value.is_empty())
}

fn properties(
    node: Option<Node<'_, '_>>,
    property: &str,
    positions: &xml::Positions<'_, '_>,
    values: &mut Values<'_, '_>,
) -> Result<KeptList<DesignProperty>, Spent> {
    let budget = values.budget();
    let mut properties = KeptList::default();
    for (index, node) in xml::named_children(budget, node, Some(xml::OD), property).enumerate() {
        let node = node?;
        if let Some(name) = xml::attr(budget, node, "name")?
            && let Some(value) = xml::attr(budget, node, "value")?
            && name != "GUID"
        {
            budget.push(
                &mut properties,
                DesignProperty {
                    name: budget.keep(name)?,
                    text: values.property(value, index + 1, || positions.element(budget, node))?,
                },
            )?;
        }
    }
    Ok(properties)
}

fn index_keys<'b, 'a>(
    budget: &'b Budget,
    node: Node<'a, '_>,
) -> Result<impl Iterator<Item = Result<&'a str, Spent>> + use<'b, 'a>, Spent> {
    let keys = xml::attr(budget, node, "index-key")?.unwrap_or_default();
    budget.work(keys.len())?;
    Ok(budget.visits(keys.split_whitespace()))
}

fn read_index(budget: &Budget, node: Node<'_, '_>) -> Result<Index, Spent> {
    let order = xml::attr(budget, node, "order")?.unwrap_or_default();
    budget.work(order.len())?;
    let mut order = order.split_whitespace();
    let mut fields = KeptList::default();
    for name in index_keys(budget, node)? {
        budget.push(
            &mut fields,
            IndexField {
                name: budget.keep(&decode_name(budget, name?)?)?,
                descending: order.next() == Some("desc"),
            },
        )?;
    }
    Ok(Index {
        name: budget.keep(xml::attr(budget, node, "index-name")?.unwrap_or_default())?,
        fields,
        primary: xml::attr(budget, node, "primary")? == Some("yes"),
        unique: xml::attr(budget, node, "unique")? == Some("yes"),
    })
}

pub(crate) fn count_rows(budget: &Budget, root: Node<'_, '_>, name: &str) -> Result<u64, Spent> {
    if !xml::is(root, None, "root") {
        return Ok(0);
    }
    let mut rows = 0;
    for node in xml::children(budget, xml::child(budget, root, "dataroot")?) {
        let node = node?;
        if node.tag_name().namespace().is_none() {
            let row_name = decode_name(budget, node.tag_name().name())?;
            budget.work(row_name.len())?;
            rows += u64::from(row_name == name);
        }
    }
    Ok(rows)
}

pub(crate) fn read_relationships(
    root: Node<'_, '_>,
    tables: &[InventoryEntry<Table>],
    linked_table_exists: impl Fn(&str) -> Result<bool, Spent>,
    part: &DocumentPath,
    positions: &xml::Positions<'_, '_>,
    diagnostics: &mut Reports<'_>,
    relationships: &mut KeptList<Relationship>,
) -> Result<(), Spent> {
    let budget = diagnostics.budget();
    let mut groups: BTreeMap<_, Vec<_>> = BTreeMap::new();
    for row in relationship_rows(budget, root) {
        let row = row?;
        let name = xml::child_text(budget, row, "szRelationship")?.unwrap_or_default();
        let ordinal = xml::number_in_child::<i64>(budget, row, "icolumn")?;
        budget.ordered_probe(groups.len(), name.len())?;
        groups.entry(name).or_default().push((ordinal, row));
    }
    // There is just one relationship part. Index the schemas once, not per row.
    let mut schemas = BTreeMap::new();
    for table in tables {
        budget.step(1)?;
        let Some(table) = table.as_read() else {
            continue;
        };
        budget.ordered_probe(schemas.len(), table.name.len())?;
        let std::collections::btree_map::Entry::Vacant(schema) = schemas.entry(table.name.as_str())
        else {
            continue;
        };
        let mut columns = BTreeSet::new();
        for field in &table.fields {
            budget.step(1)?;
            budget.ordered_probe(columns.len(), field.name.len())?;
            columns.insert(field.name.as_str());
        }
        schema.insert(columns);
    }
    let field_exists = |table: &str, field: &str| -> Result<bool, Spent> {
        budget.ordered_probe(schemas.len(), table.len())?;
        if let Some(fields) = schemas.get(table) {
            budget.ordered_probe(fields.len(), field.len())?;
            Ok(fields.contains(field))
        } else {
            linked_table_exists(table)
        }
    };
    for (name, mut rows) in groups {
        budget.step(1)?;
        let Some(&(_, first)) = rows.first() else {
            continue;
        };
        let name = budget.keep(&name)?;
        let table = budget
            .keep(&xml::child_text(budget, first, "szReferencedObject")?.unwrap_or_default())?;
        let foreign_table =
            budget.keep(&xml::child_text(budget, first, "szObject")?.unwrap_or_default())?;
        let flags = xml::number_in_child::<i64>(budget, first, "grbit")?.unwrap_or_default();
        let enforced = flags & 2 == 0;
        let id = || root_id(budget, kind::RELATIONSHIP, &name);
        if !enforced {
            try_report(
                diagnostics,
                part,
                codes::RELATIONSHIP_NOT_ENFORCED,
                Severity::Info,
                || {
                    Ok((
                        Some(positions.element(budget, first)?),
                        Some(id()?),
                        "The relationship does not enforce referential integrity.",
                    ))
                },
            )?;
        }
        let length = rows.len();
        budget.sorting(rows.iter().map(|_| 0))?;
        rows.sort_by_key(|&(ordinal, _)| ordinal);
        let mut missing = false;
        let mut fields = KeptList::default();
        for (_, row) in rows {
            budget.step(1)?;
            let column = budget
                .keep(&xml::child_text(budget, row, "szReferencedColumn")?.unwrap_or_default())?;
            let foreign_column =
                budget.keep(&xml::child_text(budget, row, "szColumn")?.unwrap_or_default())?;
            missing |= xml::number_in_child(budget, row, "ccolumn")? != Some(length)
                || !field_exists(&table, &column)?
                || !field_exists(&foreign_table, &foreign_column)?;
            budget.push(
                &mut fields,
                RelationshipField {
                    column,
                    foreign_column,
                },
            )?;
        }
        if missing {
            try_report(
                diagnostics,
                part,
                codes::RELATIONSHIP_INCOMPLETE,
                Severity::Warning,
                || {
                    Ok((
                        Some(positions.element(budget, first)?),
                        Some(id()?),
                        "The relationship refers to a missing table or field, or its column count does not match.",
                    ))
                },
            )?;
        }
        budget.push(
            relationships,
            Relationship {
                name,
                table,
                foreign_table,
                fields,
                flags,
                enforced,
                cascade_update: flags & 256 != 0,
                cascade_delete: flags & 4096 != 0,
            },
        )?;
    }
    Ok(())
}
