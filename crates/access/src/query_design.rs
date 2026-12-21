use crate::inventory::{QueryColumn, QueryDesign, QueryJoin, QueryOrder};
use crate::model::{ExternalSource, FormQueryEvidence, FormQueryExpression, Query};
use crate::number::parse_integer;
use crate::statement::{ExpressionClause, external_source, has_form_reference, has_subquery};
use crate::text::{Block, BlockKind, Property, PropertyClass, ROOT, Tree};
use crate::values::Values;
use rfm_bounded::budget::{Budget, Spent};

pub(crate) const UNPROVED_FORM_QUERY: u8 = 1;
pub(crate) const FORM_QUERY_PARAMETERS: u8 = 1 << 1;
pub(crate) const FORM_QUERY_EXTERNAL_CLAUSE: u8 = 1 << 2;
pub(crate) const FORM_QUERY_UNMAPPED_REFERENCE: u8 = 1 << 3;

pub(crate) fn form_evidence(
    budget: &Budget,
    tree: &Tree,
    query: &Query,
    other_undecided: bool,
) -> Result<FormQueryEvidence, Spent> {
    let mut evidence = FormQueryEvidence::default();
    let mut blockers = if other_undecided {
        UNPROVED_FORM_QUERY
    } else {
        0
    };
    let mut where_read = false;
    let filter = query
        .design
        .as_ref()
        .and_then(|design| design.filter.as_ref());
    for (id, block) in budget.visits(&tree.blocks).enumerate() {
        let block = block?;
        match &block.kind {
            BlockKind::Anonymous if query.design.is_some() => {
                let known = match block.parent {
                    Some(ROOT) => metadata_envelope(budget, tree, block)?,
                    // Root envelopes validate all their descendants.
                    Some(parent) => matches!(tree.blocks[parent].kind, BlockKind::Anonymous),
                    None => false,
                };
                if !known {
                    blockers |= UNPROVED_FORM_QUERY;
                }
            }
            BlockKind::Typed(name) if name.eq_ignore_ascii_case("Parameters") => {
                blockers |= FORM_QUERY_PARAMETERS;
            }
            BlockKind::Value { name, .. } => {
                if source_property(name) {
                    blockers |= FORM_QUERY_EXTERNAL_CLAUSE;
                }
                if query.design.is_some() && !block.entries.is_empty() {
                    blockers |= UNPROVED_FORM_QUERY;
                }
            }
            _ => {}
        }
        for property in block.properties(budget)? {
            let name = property.name.as_str();
            if source_property(name) {
                blockers |= FORM_QUERY_EXTERNAL_CLAUSE;
            }
            let root_expression = (id == ROOT).then(|| root_expression(name)).flatten();
            let Some(text) = property.value() else {
                continue;
            };
            let read_filter = id == ROOT
                && name == "Where"
                && !where_read
                && filter.is_some_and(|filter| filter.as_str() == text);
            where_read |= read_filter;
            if query.design.is_some() {
                if let Some(clause) = root_expression
                    && !read_filter
                {
                    // This expression is not in the typed projection of the query design.
                    budget.push(
                        &mut evidence.other_expressions,
                        FormQueryExpression {
                            clause,
                            value: budget.keep(text)?,
                        },
                    )?;
                }
                let expression = root_expression.is_some()
                    || (name == "Expression"
                        && matches!(&block.kind, BlockKind::Typed(kind)
                            if matches!(kind.as_str(), "OutputColumns" | "Joins" | "Groups" | "OrderBy")));
                let input = matches!(&block.kind, BlockKind::Typed(kind)
                    if (kind == "InputTables" && name == "Name")
                        || (kind == "Joins" && matches!(name, "LeftTable" | "RightTable")));
                if expression && has_subquery(budget, text)? {
                    blockers |= UNPROVED_FORM_QUERY;
                }
                if (expression || input)
                    && external_source(budget, text)? == ExternalSource::External
                {
                    blockers |= FORM_QUERY_EXTERNAL_CLAUSE;
                }
            }
            if id == ROOT && root_expression.is_none() {
                continue;
            }
            if !read_filter && has_form_reference(budget, text)? {
                blockers |= FORM_QUERY_UNMAPPED_REFERENCE;
            }
        }
    }
    evidence.blockers = blockers;
    Ok(evidence)
}

fn root_expression(name: &str) -> Option<ExpressionClause> {
    [
        ("Where", ExpressionClause::Criterion),
        ("Having", ExpressionClause::Having),
        ("Filter", ExpressionClause::Filter),
        ("OrderBy", ExpressionClause::Order),
        ("GroupBy", ExpressionClause::Group),
        ("SQL", ExpressionClause::Sql),
    ]
    .into_iter()
    .find_map(|(candidate, clause)| name.eq_ignore_ascii_case(candidate).then_some(clause))
}

fn source_property(name: &str) -> bool {
    ["SourceDatabase", "SourceConnect", "SourceConnectStr"]
        .iter()
        .any(|candidate| name.eq_ignore_ascii_case(candidate))
}

fn metadata_envelope(budget: &Budget, tree: &Tree, block: &Block) -> Result<bool, Spent> {
    let output_metadata = block.properties(budget)?.next().is_none();
    if !output_metadata
        && !metadata_properties(
            budget,
            block,
            ["State", "Left", "Top", "Right", "Bottom", "ColumnsShown"],
            &[],
        )?
    {
        return Ok(false);
    }
    let mut has_rows = false;
    for id in block.children(budget)? {
        has_rows = true;
        let row = &tree.blocks[id];
        if !matches!(row.kind, BlockKind::Anonymous) {
            return Ok(false);
        }
        let mut children = row.children(budget)?;
        if output_metadata {
            if !metadata_properties(
                budget,
                row,
                ["Name", "AggregateType"],
                &["ColumnHidden", "ColumnOrder", "ColumnWidth"],
            )? {
                return Ok(false);
            }
            if let Some(id) = children.next() {
                let guid = &tree.blocks[id];
                if !matches!(&guid.kind, BlockKind::Value { name, hex_lines, .. }
                    if name == "GUID" && *hex_lines > 0)
                    || !guid.entries.is_empty()
                    || children.next().is_some()
                {
                    return Ok(false);
                }
            }
        } else if !metadata_properties(
            budget,
            row,
            ["Left", "Top", "Right", "Bottom", "Name"],
            &[],
        )? || children.next().is_some()
        {
            return Ok(false);
        }
    }
    Ok(has_rows)
}

fn metadata_properties<const N: usize>(
    budget: &Budget,
    block: &Block,
    required: [&str; N],
    optional: &[&str],
) -> Result<bool, Spent> {
    let mut seen = [false; N];
    for property in block.properties(budget)? {
        let name = property.name.as_str();
        if let Some((_, seen)) = required
            .iter()
            .zip(&mut seen)
            .find(|(field, _)| **field == name)
        {
            *seen = true;
        } else if !optional.contains(&name) {
            return Ok(false);
        }
    }
    Ok(seen.into_iter().all(|field| field))
}

pub(crate) fn read(tree: &Tree, values: &mut Values<'_, '_>) -> Result<Option<QueryDesign>, Spent> {
    let budget = values.budget();
    let root = &tree.blocks[ROOT];
    if root.number(budget, "Operation")? != Some(1) {
        return Ok(None);
    }
    let option = root.property(budget, "Option")?;
    let mut design = QueryDesign::default();
    if let Some(property) = option {
        let Some(value) = parse_flag(budget, property.value().unwrap_or_default())? else {
            return Ok(None);
        };
        design.option = Some(value);
    }
    let mut blocks = [None; 5];
    for id in root.children(budget)? {
        let block = &tree.blocks[id];
        let BlockKind::Typed(name) = &block.kind else {
            continue;
        };
        let (index, read) = match name.as_str() {
            "InputTables" => (0, inputs as ReadBlock),
            "OutputColumns" => (1, columns as ReadBlock),
            "Joins" => (2, joins as ReadBlock),
            "Groups" => (3, groups as ReadBlock),
            "OrderBy" => (4, order as ReadBlock),
            _ => return Ok(None),
        };
        if blocks[index].replace(block).is_some() || !read(block, values, &mut design)? {
            return Ok(None);
        }
    }
    design.filter = values.optional(root.text(budget, "Where")?, "query filter")?;
    if let Some(property) = option {
        property.class.set(PropertyClass::Interpreted);
    }
    for block in blocks.into_iter().flatten() {
        block.represented.set(true);
        for property in block.properties(budget)? {
            property.class.set(PropertyClass::Interpreted);
        }
    }
    Ok(Some(design))
}

type ReadBlock = fn(&Block, &mut Values<'_, '_>, &mut QueryDesign) -> Result<bool, Spent>;

fn inputs(
    block: &Block,
    values: &mut Values<'_, '_>,
    design: &mut QueryDesign,
) -> Result<bool, Spent> {
    let budget = values.budget();
    rows(budget, block, ["Name"], false, |[name], _| {
        budget.push(&mut design.inputs, values.keep(name, "query input")?)?;
        Ok(true)
    })
}

fn columns(
    block: &Block,
    values: &mut Values<'_, '_>,
    design: &mut QueryDesign,
) -> Result<bool, Spent> {
    let budget = values.budget();
    rows(
        budget,
        block,
        ["Expression"],
        true,
        |[expression], alias| {
            budget.push(
                &mut design.columns,
                QueryColumn {
                    expression: values.keep(expression, "query column expression")?,
                    alias: values.optional(alias, "query column alias")?,
                },
            )?;
            Ok(true)
        },
    )
}

fn joins(
    block: &Block,
    values: &mut Values<'_, '_>,
    design: &mut QueryDesign,
) -> Result<bool, Spent> {
    let budget = values.budget();
    rows(
        budget,
        block,
        ["LeftTable", "RightTable", "Expression", "Flag"],
        false,
        |[left, right, expression, flag], _| {
            let Some(flag) = parse_flag(budget, flag)? else {
                return Ok(false);
            };
            budget.push(
                &mut design.joins,
                QueryJoin {
                    left: values.keep(left, "query join input")?,
                    right: values.keep(right, "query join input")?,
                    expression: values.keep(expression, "query join expression")?,
                    flag,
                },
            )?;
            Ok(true)
        },
    )
}

fn groups(
    block: &Block,
    values: &mut Values<'_, '_>,
    design: &mut QueryDesign,
) -> Result<bool, Spent> {
    let budget = values.budget();
    rows(
        budget,
        block,
        ["Expression", "GroupLevel"],
        false,
        |[expression, level], _| {
            if parse_flag(budget, level)?.is_none() {
                return Ok(false);
            }
            budget.push(
                &mut design.group_by,
                values.keep(expression, "query grouping expression")?,
            )?;
            Ok(true)
        },
    )
}

fn order(
    block: &Block,
    values: &mut Values<'_, '_>,
    design: &mut QueryDesign,
) -> Result<bool, Spent> {
    let budget = values.budget();
    rows(
        budget,
        block,
        ["Expression", "Flag"],
        false,
        |[expression, flag], _| {
            let Some(flag @ (0 | 1)) = parse_flag(budget, flag)? else {
                return Ok(false);
            };
            budget.push(
                &mut design.order,
                QueryOrder {
                    expression: values.keep(expression, "query ordering expression")?,
                    descending: flag == 1,
                },
            )?;
            Ok(true)
        },
    )
}

fn rows<const N: usize>(
    budget: &Budget,
    block: &Block,
    fields: [&str; N],
    has_alias: bool,
    mut read: impl FnMut([&str; N], Option<&str>) -> Result<bool, Spent>,
) -> Result<bool, Spent> {
    if block.children(budget)?.next().is_some() {
        return Ok(false);
    }
    let mut properties = block.properties(budget)?.peekable();
    while properties.peek().is_some() {
        let alias = if has_alias {
            match properties.next_if(|property| property.name == "Alias") {
                Some(property) => {
                    let Some(alias) = property.value() else {
                        return Ok(false);
                    };
                    Some(alias)
                }
                None => None,
            }
        } else {
            None
        };
        let mut row = [""; N];
        for (name, value) in fields.into_iter().zip(&mut row) {
            let Some(text) = properties
                .next_if(|property| property.name == name)
                .and_then(Property::value)
            else {
                return Ok(false);
            };
            *value = text;
        }
        if !read(row, alias)? {
            return Ok(false);
        }
    }
    Ok(true)
}

fn parse_flag(budget: &Budget, text: &str) -> Result<Option<i64>, Spent> {
    budget.work(text.len())?;
    Ok(parse_integer(text))
}
