use crate::decode::{Decoder, Parsed, Use};
use crate::error::Reason;
use crate::inventory::{
    Field, FieldKind, Filter, Inclusion, Projection, Query, Role, Scalar, Sort,
};
use crate::json::Json;
use crate::{List, Text, inventory::Ignore};

const FIELD: &str = "/field";

pub(crate) fn field(d: &mut Decoder<'_>, node: &Json) -> Parsed<Field> {
    field_in(d, node, None, true)
}

fn field_in(
    d: &mut Decoder<'_>,
    node: &Json,
    source: Option<(&Text, &Text)>,
    aggregate: bool,
) -> Parsed<Field> {
    if node
        .members()?
        .iter()
        .filter(|(key, _)| !matches!(key.as_str(), "Annotations" | "Name" | "NativeReferenceName"))
        .take(2)
        .count()
        != 1
    {
        return Err(node.invalid().at_path(FIELD));
    }
    for (kind, key, property) in [
        (FieldKind::Column, "Column", "Property"),
        (FieldKind::Measure, "Measure", "Property"),
        (FieldKind::Hierarchy, "Hierarchy", "Hierarchy"),
    ] {
        if let Some(body) = d.get(node, key)? {
            expression(d, node, key)?;
            d.classify(body, FIELD, &["Expression", property], &[], &[])?;
            let entity = entity(d, d.req(body, "Expression")?, source)?;
            return Ok(Field {
                kind,
                entity,
                name: d.text(body, property)?,
                level: None,
                aggregate: None,
                binding: None,
                at: node.at,
            });
        }
    }
    if let Some(body) = d.get(node, "HierarchyLevel")? {
        expression(d, node, "HierarchyLevel")?;
        d.classify(body, FIELD, &["Expression", "Level"], &[], &[])?;
        let inner = d.req(body, "Expression")?;
        let hierarchy = d.req(inner, "Hierarchy")?;
        expression(d, inner, "Hierarchy")?;
        d.classify(hierarchy, FIELD, &["Expression", "Hierarchy"], &[], &[])?;
        return Ok(Field {
            kind: FieldKind::Hierarchy,
            entity: entity(d, d.req(hierarchy, "Expression")?, source)?,
            name: d.text(hierarchy, "Hierarchy")?,
            level: Some(d.text(body, "Level")?),
            aggregate: None,
            binding: None,
            at: node.at,
        });
    }
    if let Some(body) = d.get(node, "Aggregation")?
        && aggregate
    {
        expression(d, node, "Aggregation")?;
        d.classify(body, FIELD, &["Expression", "Function"], &[], &[])?;
        let function = d.req(body, "Function")?;
        let function = function
            .number(d.b)?
            .as_u64()
            .filter(|n| *n <= 8)
            .ok_or_else(|| function.fail(Reason::Unsupported).at_path(FIELD))?;
        let mut inner = field_in(d, d.req(body, "Expression")?, source, false)?;
        if inner.kind != FieldKind::Column {
            return Err(body.fail(Reason::Unsupported).at_path(FIELD));
        }
        inner.aggregate = Some(function);
        inner.at = node.at;
        return Ok(inner);
    }
    Err(node.fail(Reason::Unsupported).at_path(FIELD))
}

fn expression(d: &mut Decoder<'_>, node: &Json, key: &str) -> Parsed<()> {
    d.classify(node, FIELD, &[key], &[], &["Name", "NativeReferenceName"])
}

fn entity(d: &mut Decoder<'_>, node: &Json, source: Option<(&Text, &Text)>) -> Parsed<Text> {
    expression(d, node, "SourceRef")?;
    let body = d.req(node, "SourceRef")?;
    d.classify(body, FIELD, &["Entity", "Source"], &[], &["Schema"])?;
    match (d.opt_text(body, "Entity")?, d.opt_text(body, "Source")?) {
        (Some(name), None) if source.is_none() => Ok(name),
        (None, Some(alias)) => {
            let entity = source
                .filter(|(key, _)| **key == alias)
                .map(|(_, name)| name.clone());
            entity.ok_or_else(|| body.fail(Reason::Reference).at_path(FIELD))
        }
        _ => Err(body.fail(Reason::Unsupported).at_path(FIELD)),
    }
}

pub(crate) fn query(d: &mut Decoder<'_>, node: &Json) -> Parsed<Query> {
    const PATH: &str = "/visual/query";
    d.classify(
        node,
        PATH,
        &["queryState", "sortDefinition", "isDrillDisabled"],
        &[],
        &["options"],
    )?;
    let states = d.req(node, "queryState")?;
    let mut roles = List::default();
    for child in d.b.visits(states.members()?.iter()) {
        let (name, role) = d.next(child, states)?;
        d.s.json(Use::Read, 1);
        d.classify(
            role,
            "/visual/query/queryState",
            &["projections", "showAll"],
            &[],
            &["fieldParameters"],
        )?;
        let mut projections = List::default();
        for projection in d.b.visits(d.items(d.req(role, "projections")?)?.iter()) {
            let projection = d.next(projection, role)?;
            d.classify(
                projection,
                "/visual/query/queryState/projections",
                &[
                    "field",
                    "queryRef",
                    "nativeQueryRef",
                    "displayName",
                    "format",
                    "active",
                    "hidden",
                ],
                &[],
                &[],
            )?;
            let field = field(d, d.req(projection, "field")?)?;
            d.push(
                &mut projections,
                Projection {
                    field,
                    query_ref: d.text(projection, "queryRef")?,
                    native_query_ref: d.opt_text(projection, "nativeQueryRef")?,
                    display_name: d.opt_text(projection, "displayName")?,
                    format: d.opt_text(projection, "format")?,
                    active: d.opt_bool(projection, "active")?,
                    hidden: d.opt_bool(projection, "hidden")?,
                },
                projection,
            )?;
        }
        d.push(
            &mut roles,
            Role {
                name: name.clone(),
                projections,
                show_all: d.opt_bool(role, "showAll")?,
            },
            role,
        )?;
    }
    let mut sort = List::default();
    let mut default_sort = None;
    if let Some(node) = d.get(node, "sortDefinition")? {
        d.classify(
            node,
            "/visual/query/sortDefinition",
            &["sort", "isDefaultSort"],
            &[],
            &[],
        )?;
        default_sort = d.opt_bool(node, "isDefaultSort")?;
        if let Some(keys) = d.get(node, "sort")? {
            for key in d.b.visits(d.items(keys)?.iter()) {
                let key = d.next(key, keys)?;
                d.classify(
                    key,
                    "/visual/query/sortDefinition/sort",
                    &["field", "direction"],
                    &[],
                    &[],
                )?;
                let field = field(d, d.req(key, "field")?)?;
                let direction = d
                    .choice(key, "direction", &["Ascending", "Descending"])?
                    .ok_or_else(|| key.invalid())?;
                d.push(&mut sort, Sort { field, direction }, key)?;
            }
        }
    }
    Ok(Query {
        roles,
        sort,
        default_sort,
        drill_disabled: d.opt_bool(node, "isDrillDisabled")?,
        binding: None,
    })
}

pub(crate) fn filters(
    d: &mut Decoder<'_>,
    scope: &Json,
) -> Parsed<(List<Filter>, Option<rfm_ir::DiagnosticCode>)> {
    const PATH: &str = "/filterConfig";
    let Some(config) = d.get(scope, "filterConfig")? else {
        return Ok((List::default(), None));
    };
    let (filters, blocked) =
        d.data(|d| d.retaining_child(config, PATH, |d| filter_config(d, config)))?;
    Ok((filters.unwrap_or_default(), blocked.map(Reason::code)))
}

fn filter_config(d: &mut Decoder<'_>, config: &Json) -> Parsed<List<Filter>> {
    const PATH: &str = "/filterConfig/filters";
    let mut filters = List::default();
    let pane = Ignore::EditorOrPanePresentation;
    d.classify(
        config,
        "/filterConfig",
        &["filters"],
        &[("filterSortOrder", pane)],
        &[],
    )?;
    if let Some(items) = d.get(config, "filters")? {
        for item in d.b.visits(d.items(items)?.iter()) {
            let item = d.next(item, items)?;
            if let (Some(filter), _) = d.retaining_child(item, PATH, |d| filter_entry(d, item))? {
                d.push(&mut filters, filter, item)?;
            }
        }
    }
    Ok(filters)
}

fn filter_entry(d: &mut Decoder<'_>, item: &Json) -> Parsed<Filter> {
    const PATH: &str = "/filterConfig/filters";
    let pane = Ignore::EditorOrPanePresentation;
    let (classified, blocked) = d.scoped(|d| {
        d.classify(
            item,
            PATH,
            &["name", "field", "type", "filter"],
            &[
                ("displayName", pane),
                ("ordinal", pane),
                ("restatement", pane),
                ("isHiddenInViewMode", pane),
                ("isLockedInViewMode", pane),
                ("objects", pane),
            ],
            &[],
        )
    });
    classified?;
    let name = d.text(item, "name")?;
    let condition = d.get(item, "filter")?;
    let kind = d
        .get(item, "type")?
        .map(|value| -> Parsed<_> {
            let kind = value.text()?;
            let reason = match kind.as_str() {
                "Categorical" => None,
                "Advanced" | "Exclude" | "Include" | "Passthrough" | "Range" | "RelativeDate"
                | "RelativeTime" | "TopN" | "Tuple" | "VisualTopN" => Some(Reason::Unsupported),
                _ => Some(Reason::Unhandled),
            };
            Ok((value, kind, reason))
        })
        .transpose()?;
    let mut refused_by = blocked.map(Reason::code);
    if let Some((value, _, Some(reason))) = kind {
        let diagnose =
            |d: &mut Decoder<'_>| d.diagnose_child(value, "/filterConfig/filters/type", reason);
        if condition.is_some() {
            diagnose(d)?;
            refused_by.get_or_insert(reason.code());
        } else {
            d.independent(diagnose)?;
        }
    }
    let mut slot = None;
    let mut predicate = None;
    if let Some(value) = d.get(item, "field")? {
        slot = filter_item(d, value, &mut refused_by, field)?;
    }
    if let Some(value) = condition {
        if refused_by.is_some() {
            d.replace_read(value, PATH, Use::Unhandled)?;
        } else {
            let (saved, reason) = d.retaining_child(value, PATH, |d| {
                let saved = inclusion(d, value)?;
                if let Some(saved) = &saved
                    && slot.as_ref().is_some_and(|slot| slot != &saved.field)
                {
                    return Err(value.fail(Reason::Reference));
                }
                Ok(saved)
            })?;
            if let Some(reason) = reason {
                refused_by.get_or_insert(reason.code());
            } else {
                predicate = saved.flatten();
            }
        }
    }
    Ok(Filter {
        name,
        kind: kind.map(|(_, text, _)| text.clone()),
        field: slot,
        predicate,
        refused_by,
    })
}

fn filter_item<T>(
    d: &mut Decoder<'_>,
    node: &Json,
    refused: &mut Option<rfm_ir::DiagnosticCode>,
    run: impl FnOnce(&mut Decoder<'_>, &Json) -> Parsed<T>,
) -> Parsed<Option<T>> {
    let (value, reason) = d.retaining_child(node, "/filterConfig/filters", |d| run(d, node))?;
    if let Some(reason) = reason {
        refused.get_or_insert(reason.code());
        return Ok(None);
    }
    Ok(value)
}

fn one<'a>(d: &mut Decoder<'_>, node: &'a Json) -> Parsed<&'a Json> {
    d.items(node)?;
    node.len_is_one()
        .map_err(|_| node.fail(Reason::Unsupported))
}

fn inclusion(d: &mut Decoder<'_>, node: &Json) -> Parsed<Option<Inclusion>> {
    const PATH: &str = "/filterConfig/filters/filter";
    d.classify(node, PATH, &["Version", "From", "Where"], &[], &[])?;
    if let Some(version) = d.get(node, "Version")?
        && version.number(d.b)?.as_u64() != Some(2)
    {
        return Err(version.fail(Reason::Unsupported));
    }
    let from = one(d, d.req(node, "From")?)?;
    d.classify(
        from,
        PATH,
        &["Name", "Entity", "Type"],
        &[],
        &["Schema", "Expression"],
    )?;
    let alias = d.text(from, "Name")?;
    let table = d.text(from, "Entity")?;
    if let Some(kind) = d.get(from, "Type")?
        && kind.number(d.b)?.as_u64() != Some(0)
    {
        return Err(kind.fail(Reason::Unsupported));
    }
    let clause = one(d, d.req(node, "Where")?)?;
    d.classify(clause, PATH, &["Condition"], &[], &["Target"])?;
    let condition = d.req(clause, "Condition")?;
    let Some(body) = d.get(condition, "In")? else {
        d.diagnose_child(
            condition,
            "/filterConfig/filters/filter/Where/Condition",
            Reason::Unsupported,
        )?;
        return Ok(None);
    };
    d.classify(condition, PATH, &["In"], &[], &[])?;
    d.classify(body, PATH, &["Expressions", "Values"], &[], &["Table"])?;
    let expr = one(d, d.req(body, "Expressions")?)?;
    let field = field_in(d, expr, Some((&alias, &table)), false)?;
    if field.kind != FieldKind::Column {
        return Err(expr.fail(Reason::Unsupported));
    }
    let mut values = List::default();
    let tuples = d.req(body, "Values")?;
    for tuple in d.b.visits(d.items(tuples)?.iter()) {
        let tuple = d.next(tuple, tuples)?;
        let expression = one(d, tuple)?;
        let value = literal(d, expression, PATH)?;
        d.push(&mut values, value, tuple)?;
    }
    Ok(Some(Inclusion { field, values }))
}

pub(crate) fn literal(d: &mut Decoder<'_>, node: &Json, path: &'static str) -> Parsed<Scalar> {
    let Some(value) = d.get(node, "Literal")? else {
        return Err(node.fail(Reason::Unsupported).at_path(path));
    };
    d.classify(node, path, &["Literal"], &[], &[])?;
    d.classify(value, path, &["Value"], &[], &[])?;
    let body = d.req(value, "Value")?;
    let spelling = body.text()?;
    let scalar = match spelling.as_str() {
        "null" => Scalar::Null,
        "true" => Scalar::Boolean(true),
        "false" => Scalar::Boolean(false),
        value if value.starts_with('\'') => Scalar::Text(
            d.next(d.b.quoted_literal(value), body)?
                .ok_or_else(|| body.invalid().at_path(path))?,
        ),
        value => {
            let decimal = d.next(d.b.numeric_literal(value), body)?;
            match decimal {
                Some(crate::budget::NumericLiteral::Integer(n)) => Scalar::Integer(n),
                Some(crate::budget::NumericLiteral::Decimal(n)) => Scalar::Decimal(n),
                None => return Err(body.fail(Reason::Unsupported).at_path(path)),
            }
        }
    };
    Ok(scalar)
}
