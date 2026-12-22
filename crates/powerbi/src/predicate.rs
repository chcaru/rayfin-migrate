use crate::decode::{Decoder, Parsed, Use};
use crate::error::Reason;
use crate::inventory::{ComparisonKind, Field, FieldKind, Predicate, Scalar, TopDirection};
use crate::json::Json;
use crate::{List, Text, budget::Index, query};

pub(crate) const FILTER: &str = "/filterConfig/filters/filter";
const CONDITION: &str = "/filterConfig/filters/filter/Where/Condition";
const FILTER_TYPE: &str = "/filterConfig/filters/type";
pub(crate) const SELECTION: &str = "/visual/objects/general/properties/filter/filter";

#[derive(Clone, Copy)]
struct Subquery<'a> {
    alias: &'a Text,
    expression: Option<&'a Json>,
    sources: &'a Json,
}

#[derive(Default)]
struct Sources<'a> {
    entities: Index<Text>,
    subquery: Option<Subquery<'a>>,
}

pub(crate) fn filter(
    d: &mut Decoder<'_>,
    node: &Json,
    category: Option<(&Json, &Text)>,
) -> Parsed<Option<Predicate>> {
    saved(d, node, category, false)
}

pub(crate) fn selection(d: &mut Decoder<'_>, node: &Json) -> Parsed<Option<Predicate>> {
    saved(d, node, None, true)
}

fn saved(
    d: &mut Decoder<'_>,
    node: &Json,
    category: Option<(&Json, &Text)>,
    selection: bool,
) -> Parsed<Option<Predicate>> {
    let path = if selection { SELECTION } else { FILTER };
    let sibling = category.map(|(node, _)| (node, FILTER_TYPE));
    let (value, _) = d.pointed_child(node, (node, path), sibling, None, |d| {
        definition(d, node, path, category, selection)
    })?;
    Ok(value.flatten())
}

fn definition(
    d: &mut Decoder<'_>,
    node: &Json,
    path: &'static str,
    category: Option<(&Json, &Text)>,
    selection: bool,
) -> Parsed<Option<Predicate>> {
    shape(d, node, path, &["Version", "From", "Where"], &[])?;
    version(d, node, false)?;
    let clauses = d.req(node, "Where")?;
    let clause = match &d.items(clauses)?[..] {
        [clause] => clause,
        [_, extra, ..] => return Err(extra.fail(Reason::Unsupported)),
        [] => return Err(clauses.invalid()),
    };
    if let Some(target) = d.get(clause, "Target")? {
        return Err(target.fail(Reason::Unsupported).at_path(path));
    }
    if selection && let Some(annotation) = d.get(clause, "Annotations")? {
        return Err(annotation.fail(Reason::Unsupported).at_path(path));
    }
    d.classify(clause, path, &["Condition"], &[], &[])?;
    let root = d.req(clause, "Condition")?;
    let condition_path = if selection { SELECTION } else { CONDITION };

    let top_n = if let Some((at, name)) = category {
        let is_top_n = if let Some(body) = d.get(root, "In")? {
            d.get(body, "Table")?.is_some()
        } else {
            false
        };
        if (name.as_str() == "TopN") != is_top_n {
            return Err(at.fail(Reason::Unsupported).at_path(FILTER_TYPE));
        }
        is_top_n
    } else {
        false
    };
    let sources = sources(d, d.req(node, "From")?, path, top_n)?;
    let deferred = sources.subquery.and_then(|query| query.expression);
    let (mut result, _) = d.pointed_child(root, (node, path), None, deferred, |d| {
        condition(d, root, &sources.entities, condition_path, sources.subquery)
    })?;
    if let Some((at, name)) = category
        && name.as_str() == "Exclude"
        && let Some(condition) = &result
        && !matches!(condition, Predicate::Not { expression } if matches!(**expression, Predicate::In { .. }))
    {
        return Err(at.fail(Reason::Unsupported).at_path(FILTER_TYPE));
    }
    if let Some(predicate) = &mut result {
        locate_fields(d, node, path, predicate)?;
    }
    Ok(result)
}

fn locate_fields(
    d: &Decoder<'_>,
    root: &Json,
    base: &'static str,
    predicate: &mut Predicate,
) -> Parsed<()> {
    d.next(d.b.step(1), root)?;
    let locate = |field: &mut Field| -> Parsed<()> {
        let (_, path) = d
            .pointer(root, base, field.at, false)?
            .ok_or_else(|| root.fail(Reason::CoverageInvariant))?;
        field.predicate_path = Some(path);
        Ok(())
    };
    match predicate {
        Predicate::In { field, .. }
        | Predicate::Comparison { field, .. }
        | Predicate::Between { field, .. }
        | Predicate::Contains { field, .. }
        | Predicate::StartsWith { field, .. } => locate(field),
        Predicate::TopN {
            field,
            selected,
            order_by,
            ..
        } => {
            locate(field)?;
            locate(selected)?;
            locate(order_by)
        }
        Predicate::Not { expression } => locate_fields(d, root, base, expression),
        Predicate::And { left, right } | Predicate::Or { left, right } => {
            locate_fields(d, root, base, left)?;
            locate_fields(d, root, base, right)
        }
    }
}

fn version(d: &Decoder<'_>, node: &Json, required: bool) -> Parsed<()> {
    match d.get(node, "Version")? {
        Some(value) if value.number(d.b)?.as_u64() != Some(2) => {
            Err(value.fail(Reason::Unsupported))
        }
        None if required => Err(node.invalid()),
        _ => Ok(()),
    }
}

fn single<'a>(d: &mut Decoder<'_>, node: &'a Json, multiple: Reason) -> Parsed<&'a Json> {
    match &d.items(node)?[..] {
        [item] => Ok(item),
        [] => Err(node.invalid()),
        _ => Err(node.fail(multiple)),
    }
}

fn shape(
    d: &mut Decoder<'_>,
    node: &Json,
    path: &'static str,
    read: &[&str],
    refused: &[&str],
) -> Parsed<()> {
    for member in d.b.visits(node.members()?.iter()) {
        let (key, child) = d.next(member, node)?;
        if !read.contains(&key.as_str()) {
            let reason = if refused.contains(&key.as_str()) {
                Reason::Unsupported
            } else {
                Reason::Unhandled
            };
            return Err(child.fail(reason).at_path(path));
        }
        d.s.json(Use::Read, 1);
    }
    Ok(())
}

fn sources<'a>(
    d: &mut Decoder<'_>,
    from: &'a Json,
    path: &'static str,
    top_n: bool,
) -> Parsed<Sources<'a>> {
    let mut out = Sources::default();
    for item in d.b.visits(d.items(from)?.iter()) {
        let item = d.next(item, from)?;
        let alias = d.req(item, "Name")?.text()?;
        if out.subquery.is_some_and(|query| query.alias == alias)
            || d.next(out.entities.get(d.b, alias), item)?.is_some()
        {
            return Err(item.fail(Reason::Unsupported).at_path(path));
        }
        let kind = d.get(item, "Type")?;
        match kind
            .map(|value| value.number(d.b))
            .transpose()?
            .map(|n| n.as_u64())
        {
            None | Some(Some(0)) => {
                shape(
                    d,
                    item,
                    path,
                    &["Name", "Entity", "Type"],
                    &["Schema", "Expression"],
                )?;
                let entity = d.text(item, "Entity")?;
                d.next(out.entities.insert(d.b, alias.clone(), entity), item)?;
            }
            Some(Some(2)) if top_n && out.subquery.is_none() => {
                shape(
                    d,
                    item,
                    path,
                    &["Name", "Type", "Expression"],
                    &["Schema", "Entity"],
                )?;
                out.subquery = Some(Subquery {
                    alias,
                    expression: d.get(item, "Expression")?,
                    sources: from,
                });
            }
            _ => return Err(kind.unwrap_or(item).fail(Reason::Unsupported).at_path(path)),
        }
    }
    if out.entities.iter().next().is_none() {
        return Err(from.invalid().at_path(path));
    }
    if top_n != out.subquery.is_some() {
        return Err(from.fail(Reason::Unsupported).at_path(path));
    }
    Ok(out)
}

fn unexpected(key: &str) -> Reason {
    match key {
        "DateSpan" | "DateAdd" | "Now" | "ScopedEval" | "FilteredEval" | "AnyValue"
        | "DefaultValue" | "Exists" | "Arithmetic" | "Subquery" | "Literal" | "Column"
        | "Measure" | "Aggregation" | "Hierarchy" | "HierarchyLevel" => Reason::Unsupported,
        _ => Reason::Unhandled,
    }
}

fn expression(node: &Json) -> Parsed<(&str, &Json)> {
    let mut members = node.members()?.iter();
    let (key, body) = members.next().ok_or_else(|| node.invalid())?;
    if let Some((_, extra)) = members.next() {
        return Err(extra.fail(Reason::Unhandled));
    }
    Ok((key.as_str(), body))
}

fn operand<'a>(
    d: &mut Decoder<'_>,
    node: &'a Json,
    entities: &Index<Text>,
    path: &'static str,
    named: bool,
) -> Parsed<(Field, Option<&'a Text>)> {
    let mut found = false;
    for member in d.b.visits(node.members()?.iter()) {
        let (key, child) = d.next(member, node)?;
        match key.as_str() {
            "Column" | "Measure" | "Aggregation" | "HierarchyLevel" if !found => found = true,
            "Annotations" | "Name" | "NativeReferenceName" => {}
            other => return Err(child.fail(unexpected(other)).at_path(path)),
        }
    }
    if !found {
        return Err(node.invalid().at_path(path));
    }
    query::field_in(d, node, Some(entities), true, named).map_err(|f| f.at_path(path))
}

fn condition(
    d: &mut Decoder<'_>,
    node: &Json,
    entities: &Index<Text>,
    path: &'static str,
    subquery: Option<Subquery<'_>>,
) -> Parsed<Predicate> {
    let (key, body) = expression(node)?;
    let nested = |d: &mut Decoder<'_>, key| {
        let expr = d.req(body, key)?;
        let predicate = condition(d, expr, entities, path, None)?;
        d.next(d.b.boxed(predicate), expr)
    };
    d.s.json(Use::Read, 1);
    Ok(match key {
        "In" => inclusion(d, body, entities, path, subquery)?,
        "Not" => {
            shape(d, body, path, &["Expression"], &[])?;
            Predicate::Not {
                expression: nested(d, "Expression")?,
            }
        }
        "And" | "Or" => {
            shape(d, body, path, &["Left", "Right"], &[])?;
            let left = nested(d, "Left")?;
            let right = nested(d, "Right")?;
            if key == "And" {
                Predicate::And { left, right }
            } else {
                Predicate::Or { left, right }
            }
        }
        "Comparison" | "Contains" | "StartsWith" => {
            let read = ["Left", "Right", "ComparisonKind"];
            shape(
                d,
                body,
                path,
                &read[..if key == "Comparison" { 3 } else { 2 }],
                &[],
            )?;
            let (field, _) = operand(d, d.req(body, "Left")?, entities, path, false)?;
            let right = d.req(body, "Right")?;
            let value = literal(d, right, path)?;
            if key == "Comparison" {
                let operator = d.req(body, "ComparisonKind")?;
                let operator = match operator.number(d.b)?.as_u64() {
                    Some(0) => ComparisonKind::Equal,
                    Some(1) => ComparisonKind::GreaterThan,
                    Some(2) => ComparisonKind::GreaterThanOrEqual,
                    Some(3) => ComparisonKind::LessThan,
                    Some(4) => ComparisonKind::LessThanOrEqual,
                    _ => return Err(operator.invalid().at_path(path)),
                };
                Predicate::Comparison {
                    field,
                    operator,
                    value,
                }
            } else {
                let Scalar::Text(text) = value else {
                    return Err(right.fail(Reason::Unsupported).at_path(path));
                };
                if key == "Contains" {
                    Predicate::Contains { field, text }
                } else {
                    Predicate::StartsWith { field, text }
                }
            }
        }
        "Between" => {
            shape(
                d,
                body,
                path,
                &["Expression", "LowerBound", "UpperBound"],
                &[],
            )?;
            let (field, _) = operand(d, d.req(body, "Expression")?, entities, path, false)?;
            let lower = literal(d, d.req(body, "LowerBound")?, path)?;
            let upper = literal(d, d.req(body, "UpperBound")?, path)?;
            Predicate::Between {
                field,
                lower,
                upper,
            }
        }
        _ => return Err(body.fail(unexpected(key)).at_path(path)),
    })
}

fn inclusion(
    d: &mut Decoder<'_>,
    body: &Json,
    entities: &Index<Text>,
    path: &'static str,
    subquery: Option<Subquery<'_>>,
) -> Parsed<Predicate> {
    let table = d.get(body, "Table")?;
    if let Some(table) = table {
        let subquery = subquery.ok_or_else(|| table.fail(Reason::Unsupported).at_path(path))?;
        shape(d, body, path, &["Expressions", "Table"], &["Values"])?;
        let outer = single(d, d.req(body, "Expressions")?, Reason::Unsupported)?;
        let (field, alias) = ranked_field(d, outer, entities, path, false)?;
        if field.kind != FieldKind::Column || field.aggregate.is_some() {
            return Err(outer.fail(Reason::Unsupported).at_path(path));
        }
        return top_n(d, table, subquery, (field, alias), path);
    }
    shape(d, body, path, &["Expressions", "Values"], &[])?;
    let expr = single(d, d.req(body, "Expressions")?, Reason::Unsupported)?;
    let (field, _) = operand(d, expr, entities, path, false)?;
    let tuples = d.req(body, "Values")?;
    let mut values = List::default();
    for tuple in d.b.visits(d.items(tuples)?.iter()) {
        let tuple = d.next(tuple, tuples)?;
        let value = single(d, tuple, Reason::Invalid)?;
        let value = literal(d, value, path)?;
        d.push(&mut values, value, tuple)?;
    }
    Ok(Predicate::In { field, values })
}

fn ranked_field<'a>(
    d: &mut Decoder<'_>,
    node: &'a Json,
    entities: &Index<Text>,
    path: &'static str,
    named: bool,
) -> Parsed<(Field, &'a Text)> {
    let (field, alias) = operand(d, node, entities, path, named).map_err(|mut f| {
        if f.reason == Reason::Reference {
            f.reason = Reason::Unsupported;
        }
        f
    })?;
    Ok((field, alias.ok_or_else(|| node.invalid().at_path(path))?))
}

fn subquery_node<'a>(
    d: &mut Decoder<'_>,
    table: &'a Json,
    subquery: Subquery<'a>,
    path: &'static str,
) -> Parsed<&'a Json> {
    let expr = if let Some(source) = d.get(table, "SourceRef")? {
        shape(d, table, path, &["SourceRef"], &[])?;
        shape(d, source, path, &["Source"], &[])?;
        let name = d.req(source, "Source")?;
        if name.text()? != subquery.alias {
            return Err(name.fail(Reason::Unsupported).at_path(path));
        }
        subquery.expression.ok_or_else(|| source.invalid())?
    } else if subquery.expression.is_none() {
        table
    } else {
        return Err(table.fail(Reason::Unsupported).at_path(path));
    };
    let node = d
        .get(expr, "Subquery")?
        .ok_or_else(|| expr.fail(Reason::Unsupported))?;
    shape(d, expr, path, &["Subquery"], &[])?;
    shape(d, node, path, &["Query"], &[])?;
    d.req(node, "Query")
}

fn source_with<'a>(
    d: &Decoder<'_>,
    from: &'a Json,
    key: &str,
    name: &Text,
) -> Parsed<Option<&'a Json>> {
    for entry in d.b.visits(from.items()?.iter()) {
        let entry = d.next(entry, from)?;
        if let Some(value) = d.get(entry, key)?
            && value.text()? == name
        {
            return Ok(Some(entry));
        }
    }
    Ok(None)
}

fn top_n(
    d: &mut Decoder<'_>,
    table: &Json,
    subquery: Subquery<'_>,
    (field, outer_alias): (Field, &Text),
    path: &'static str,
) -> Parsed<Predicate> {
    let node = subquery_node(d, table, subquery, path)?;
    shape(
        d,
        node,
        path,
        &["Version", "From", "Select", "OrderBy", "Top"],
        &["Where", "GroupBy", "VisualShape", "Transform"],
    )?;
    version(d, node, true)?;
    let from = d.req(node, "From")?;
    let sources = sources(d, from, path, false)?;
    let select = single(d, d.req(node, "Select")?, Reason::Unsupported)?;
    let (selected, selected_alias) = ranked_field(d, select, &sources.entities, path, true)?;
    if selected != field {
        let target = if selected.entity == field.entity {
            select
        } else if source_with(d, subquery.sources, "Entity", &selected.entity)?.is_some() {
            source_with(d, subquery.sources, "Name", outer_alias)?.unwrap_or(select)
        } else {
            source_with(d, from, "Name", selected_alias)?.unwrap_or(select)
        };
        return Err(target.fail(Reason::Unsupported).at_path(path));
    }
    let order = single(d, d.req(node, "OrderBy")?, Reason::Unsupported)?;
    shape(d, order, path, &["Direction", "Expression"], &[])?;
    let direction = d.req(order, "Direction")?;
    let direction = match direction.number(d.b)?.as_u64() {
        Some(1) => TopDirection::Ascending,
        Some(2) => TopDirection::Descending,
        _ => return Err(direction.invalid().at_path(path)),
    };
    let expression = d.req(order, "Expression")?;
    let (order_by, order_alias) = ranked_field(d, expression, &sources.entities, path, false)?;
    if order_by.kind != FieldKind::Measure && order_by.aggregate.is_none() {
        return Err(expression.fail(Reason::Unsupported).at_path(path));
    }
    for entry in d.b.visits(sources.entities.iter()) {
        let (alias, _) = d.next(entry, from)?;
        if alias != selected_alias && alias != order_alias {
            let source = source_with(d, from, "Name", alias)?.unwrap_or(from);
            return Err(source.fail(Reason::Unsupported).at_path(path));
        }
    }
    let top = d.req(node, "Top")?;
    let count = top
        .number(d.b)?
        .as_u64()
        .filter(|n| *n > 0)
        .ok_or_else(|| top.invalid())?;
    Ok(Predicate::TopN {
        field,
        selected,
        order_by: d.next(d.b.boxed(order_by), expression)?,
        direction,
        count,
    })
}

fn literal(d: &mut Decoder<'_>, node: &Json, path: &'static str) -> Parsed<Scalar> {
    let (key, body) = expression(node)?;
    if key != "Literal" {
        return Err(body.fail(unexpected(key)).at_path(path));
    }
    shape(d, body, path, &["Value"], &[])?;
    let value = d.req(body, "Value")?;
    d.s.json(Use::Read, 1);
    let Some(date) = value.text()?.as_str().strip_prefix("datetime'") else {
        return query::scalar(d, value, path);
    };
    let date = date
        .strip_suffix('\'')
        .ok_or_else(|| value.invalid().at_path(path))?;
    d.next(d.b.work(date.len()), value)?;
    if !datetime(date) {
        return Err(value.invalid().at_path(path));
    }
    Ok(Scalar::DateTime(d.next(d.b.text(date), value)?))
}

fn datetime(value: &str) -> bool {
    fn digits(value: &str) -> Option<u32> {
        value.bytes().try_fold(0_u32, |n, digit| {
            if digit.is_ascii_digit() {
                n.checked_mul(10)?.checked_add(u32::from(digit - b'0'))
            } else {
                None
            }
        })
    }

    let digits_at = |start, end| value.get(start..end).and_then(digits);
    let (Some(year), Some(month), Some(day), Some(hour), Some(min), Some(sec)) = (
        digits_at(0, 4),
        digits_at(5, 7),
        digits_at(8, 10),
        digits_at(11, 13),
        digits_at(14, 16),
        digits_at(17, 19),
    ) else {
        return false;
    };
    let max_day = match month {
        4 | 6 | 9 | 11 => 30,
        2 if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) => 29,
        2 => 28,
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        _ => 0,
    };
    if year == 0
        || day == 0
        || day > max_day
        || hour > 23
        || min > 59
        || sec > 59
        || value.get(4..5) != Some("-")
        || value.get(7..8) != Some("-")
        || !matches!(value.get(10..11), Some("T" | " "))
        || value.get(13..14) != Some(":")
        || value.get(16..17) != Some(":")
    {
        return false;
    }
    let tail = &value[19..];
    let tail = if let Some(fraction) = tail.strip_prefix('.') {
        let len = fraction.bytes().take_while(u8::is_ascii_digit).count();
        if len == 0 {
            return false;
        }
        &fraction[len..]
    } else {
        tail
    };
    matches!(tail, "" | "Z" | "z")
        || tail.len() == 6
            && matches!(tail.get(..1), Some("+" | "-"))
            && tail.get(3..4) == Some(":")
            && tail.get(1..3).and_then(digits).is_some_and(|n| n <= 23)
            && tail.get(4..6).and_then(digits).is_some_and(|n| n <= 59)
}
