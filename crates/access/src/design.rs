use rfm_ir::{DocumentPath, NodeId, Severity};

use crate::codes;
use crate::diagnose::{Reports, report};
use crate::inventory::{
    Control, ControlDefault, Design, DesignProperty, Event, EventHandler, EventOwner, GroupLevel,
    HeldAs, Query, Section, SqlSource,
};
use crate::names;
use crate::text::{Block, BlockId, BlockKind, Property, PropertyClass, ROOT, Tree};
use crate::values::{UndecidedCause, Values};
use crate::working::{BTreeMap, BTreeSet, Vec};
use rfm_bounded::budget::{Budget, Kept, KeptList, Spent};

pub(crate) fn has_overlong_name(
    budget: &Budget,
    tree: &Tree,
    is_report: bool,
) -> Result<bool, Spent> {
    let Some(root) = design_root(budget, tree, is_report)? else {
        return Ok(false);
    };
    if long_block_name(budget, &tree.blocks[root])? || long_event_name(budget, &tree.blocks[root])?
    {
        return Ok(true);
    }
    let mut stack = Vec::new();
    for (id, kind) in inside_unnamed_blocks(budget, tree, root, false)? {
        budget.step(1)?;
        if is_report && kind == "BreakLevel" {
            if long_block_name(budget, &tree.blocks[id])? {
                return Ok(true);
            }
        } else if section_kind(kind, is_report) && block_name(budget, &tree.blocks[id])?.is_some() {
            if long_block_name(budget, &tree.blocks[id])?
                || long_event_name(budget, &tree.blocks[id])?
            {
                return Ok(true);
            }
            let children = inside_unnamed_blocks(budget, tree, id, false)?;
            budget.step(children.len() as u64)?;
            stack.extend(children);
            while let Some((id, kind)) = stack.pop() {
                budget.step(1)?;
                let block = &tree.blocks[id];
                if control_kind(kind) && block_name(budget, block)?.is_some() {
                    if long_block_name(budget, block)? || long_event_name(budget, block)? {
                        return Ok(true);
                    }
                    let children = inside_unnamed_blocks(budget, tree, id, false)?;
                    budget.step(children.len() as u64)?;
                    stack.extend(children);
                }
            }
        }
    }
    Ok(false)
}

fn block_name<'a>(budget: &Budget, block: &'a Block) -> Result<Option<&'a str>, Spent> {
    Ok(block
        .property(budget, "Name")?
        .and_then(Property::value)
        .filter(|s| !s.is_empty()))
}

fn long_block_name(budget: &Budget, block: &Block) -> Result<bool, Spent> {
    match block_name(budget, block)? {
        Some(name) => names::too_long(budget, name),
        None => Ok(false),
    }
}

fn long_event_name(budget: &Budget, block: &Block) -> Result<bool, Spent> {
    for property in block.properties(budget)? {
        if event_name(&property.name)
            && let Some(value) = property.value()
            && !value.starts_with('=')
            && names::too_long(budget, value)?
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn design_root(budget: &Budget, tree: &Tree, is_report: bool) -> Result<Option<BlockId>, Spent> {
    let design_type = if is_report { "Report" } else { "Form" };
    Ok(tree.blocks[ROOT]
        .children(budget)?
        .find(|&id| matches!(&tree.blocks[id].kind, BlockKind::Typed(kind) if kind == design_type)))
}

pub(crate) fn read_query(
    tree: &Tree,
    name: Kept,
    id: &NodeId,
    part: &DocumentPath,
    diagnostics: &mut Reports<'_>,
) -> Result<Query, Spent> {
    let budget = diagnostics.budget();
    let root = &tree.blocks[ROOT];
    let sql = root.text(budget, "SQL")?;
    let held_as = if sql.is_some() {
        HeldAs::Sql
    } else if root.declares(budget, "Operation")? {
        HeldAs::DesignTree
    } else {
        HeldAs::Other
    };
    // Nonempty Connect is the measured pass-through evidence. ReturnsRecords is also
    // written for ordinary queries, and the package has no measured kind token.
    let mut has_connection_string = false;
    for connection in root.named_properties(budget, "Connect")? {
        has_connection_string |= connection.has_text();
    }
    if has_connection_string {
        report(
            diagnostics,
            part,
            codes::QUERY_CONNECTION,
            Severity::Warning,
            || {
                (
                    None,
                    Some(id.clone()),
                    "The query has a connection string. The string was not kept.",
                )
            },
        )?;
    }
    let mut values = Values::new(part, id, diagnostics);
    let sql_source = if held_as == HeldAs::Sql {
        SqlSource::Package
    } else {
        values.observe_undecided(UndecidedCause::EngineSql)?;
        SqlSource::Engine
    };
    check_case_variants(
        root,
        [
            ("SQL", UndecidedCause::SqlCase),
            ("Connect", UndecidedCause::ConnectCase),
        ],
        &mut values,
    )?;
    if has_connection_string {
        values.observe_external();
    }
    check_statements(root, "SQL", UndecidedCause::AmbiguousSql, &mut values)?;
    let sql = values.optional(sql, "SQL")?;
    let (first_keyword, declares_parameters) =
        sql_header(budget, sql.as_deref().unwrap_or_default())?;
    check_unvisited(&tree.blocks[(ROOT + 1)..], ["SQL", "Connect"], &mut values)?;
    let design = if held_as == HeldAs::DesignTree {
        crate::query_design::read(tree, &mut values)?
    } else {
        None
    };
    let properties = |name| -> Result<_, Spent> {
        Ok(root
            .properties(budget)?
            .filter(move |p| p.name.eq_ignore_ascii_case(name)))
    };
    let active = |property| -> Result<bool, Spent> {
        let mut values = properties(property)?.peekable();
        Ok(values.peek().is_none() || values.any(|p| p.value() != Some("0")))
    };
    let saved_filter = active("FilterOnLoad")?
        && (properties("Filter")?.any(|p| p.value().is_some_and(|s| !s.is_empty()))
            || root.children(budget)?.any(|id| {
                matches!(&tree.blocks[id].kind, BlockKind::Value { name, .. } if name.eq_ignore_ascii_case("Filter"))
            }));
    let mut saved_sort = None;
    if active("OrderByOn")? {
        if root.children(budget)?.any(|id| {
            matches!(&tree.blocks[id].kind, BlockKind::Value { name, .. } if name.eq_ignore_ascii_case("OrderBy"))
        }) {
            saved_sort = Some(budget.keep("")?);
        } else {
            for property in properties("OrderBy")? {
                if let Some(value) = property.value().filter(|s| !s.is_empty()) {
                    // Multiple different saved texts have no single known ordering.
                    if saved_sort.as_deref().is_some_and(|old| old != value) {
                        saved_sort = Some(budget.keep("")?);
                        break;
                    }
                    saved_sort = Some(budget.keep(value)?);
                }
            }
        }
    }
    Ok(Query {
        name,
        held_as,
        sql_source,
        sql: sql.filter(|sql| !sql.is_empty()),
        design,
        first_keyword,
        declares_parameters,
        has_connection_string,
        external_source: values.external_source(),
        saved_filter,
        saved_sort,
    })
}

pub(crate) fn sql_header(budget: &Budget, statement: &str) -> Result<(Option<Kept>, bool), Spent> {
    budget.work(statement.len())?;
    let statement = statement.trim_start();
    let declares_parameters = statement
        .split_whitespace()
        .next()
        .is_some_and(|word| word.eq_ignore_ascii_case("PARAMETERS"));
    let after_parameters = if declares_parameters {
        statement.split_once(';').map_or(statement, |(_, sql)| sql)
    } else {
        statement
    };
    let first_keyword = after_parameters
        .split_whitespace()
        .next()
        .map(|word| {
            budget.work(word.len())?;
            budget.keep(&word.to_uppercase())
        })
        .transpose()?;
    Ok((first_keyword, declares_parameters))
}

pub(crate) fn read_design(
    tree: &Tree,
    name: Kept,
    is_report: bool,
    values: &mut Values<'_, '_>,
) -> Result<(Design, KeptList<GroupLevel>), Spent> {
    let budget = values.budget();
    let root = design_root(budget, tree, is_report)?;
    let block = root.map(|id| &tree.blocks[id]);
    if let Some(block) = block {
        check_statements(
            block,
            "RecordSource",
            UndecidedCause::AmbiguousRecordSource,
            values,
        )?;
        check_case_variants(
            block,
            [("RecordSource", UndecidedCause::RecordSourceCase)],
            values,
        )?;
    } else {
        values.observe_undecided(UndecidedCause::MissingDesignRoot)?;
    }
    let mut design = Design {
        name,
        document: budget.keep(values.part())?,
        record_source: values.optional(
            block
                .map(|block| block.nonempty_text(budget, "RecordSource"))
                .transpose()?
                .flatten(),
            "record source",
        )?,
        caption: values.optional(
            block
                .map(|block| block.nonempty_text(budget, "Caption"))
                .transpose()?
                .flatten(),
            "caption",
        )?,
        has_code: tree.code_lines > 0,
        control_defaults: KeptList::default(),
        sections: KeptList::default(),
        controls: KeptList::default(),
        events: KeptList::default(),
        external_source: values.external_source(),
        properties: keep_properties(&tree.blocks[ROOT], values)?,
    };
    let mut group_levels = KeptList::default();
    let statement_names = ["RecordSource", "RowSource"];
    let Some(root) = root else {
        check_unvisited(&tree.blocks, statement_names, values)?;
        return Ok((design, group_levels));
    };
    read_events(tree, root, None, &mut design.events, values)?;
    add_properties(&tree.blocks[root], &mut design.properties, values)?;
    for (id, kind) in inside_unnamed_blocks(budget, tree, root, true)? {
        budget.step(1)?;
        let block = &tree.blocks[id];
        if kind == "BreakLevel" {
            if is_report {
                budget.push(
                    &mut group_levels,
                    GroupLevel {
                        control_source: values.optional(
                            block.nonempty_text(budget, "ControlSource")?,
                            "control source",
                        )?,
                        group_header: block.declares(budget, "GroupHeader")?,
                        group_footer: block.declares(budget, "GroupFooter")?,
                        properties: keep_properties(block, values)?,
                    },
                )?;
            }
        } else if control_kind(kind) && block.property(budget, "Name")?.is_none() {
            budget.push(
                &mut design.control_defaults,
                ControlDefault {
                    kind: budget.keep(kind)?,
                    properties: keep_properties(block, values)?,
                },
            )?;
        } else if section_kind(kind, is_report)
            && let Some(name) = block.nonempty_text(budget, "Name")?
        {
            let section = design.sections.len();
            read_events(
                tree,
                id,
                Some(EventOwner::Section(section)),
                &mut design.events,
                values,
            )?;
            read_controls(tree, id, section, &mut design, values)?;
            budget.push(
                &mut design.sections,
                Section {
                    kind: budget.keep(kind)?,
                    name: budget.keep(name)?,
                    properties: keep_properties(block, values)?,
                },
            )?;
        }
    }
    check_unvisited(&tree.blocks, statement_names, values)?;
    design.external_source = values.external_source();
    Ok((design, group_levels))
}

fn check_statements(
    block: &Block,
    name: &str,
    ambiguous: UndecidedCause,
    values: &mut Values<'_, '_>,
) -> Result<(), Spent> {
    for property in block.named_properties(values.budget(), name)? {
        property.statement_visited.set(true);
        if let Some(text) = property.value() {
            values.check_statement(text, ambiguous)?;
        }
    }
    Ok(())
}

fn check_case_variants<const N: usize>(
    block: &Block,
    properties: [(&str, UndecidedCause); N],
    values: &mut Values<'_, '_>,
) -> Result<(), Spent> {
    let found = block.case_variants(values.budget(), properties.map(|(name, _)| name))?;
    for (found, (_, cause)) in found.into_iter().zip(properties) {
        if found {
            values.observe_undecided(cause)?;
        }
    }
    Ok(())
}

fn check_unvisited(
    blocks: &[Block],
    names: [&str; 2],
    values: &mut Values<'_, '_>,
) -> Result<(), Spent> {
    let budget = values.budget();
    for block in blocks {
        budget.step(1)?;
        if block.properties(budget)?.any(|property| {
            !property.statement_visited.get()
                && property.class.get() != PropertyClass::Unhandled
                && names
                    .iter()
                    .any(|name| property.name.eq_ignore_ascii_case(name))
        }) {
            return values.observe_undecided(UndecidedCause::UncheckedStatement);
        }
    }
    Ok(())
}

fn keep_properties(
    block: &Block,
    values: &mut Values<'_, '_>,
) -> Result<KeptList<DesignProperty>, Spent> {
    let mut properties = KeptList::default();
    add_properties(block, &mut properties, values)?;
    Ok(properties)
}

fn add_properties(
    block: &Block,
    properties: &mut KeptList<DesignProperty>,
    values: &mut Values<'_, '_>,
) -> Result<(), Spent> {
    let budget = values.budget();
    block.represented.set(true);
    for (index, property) in block.properties(budget)?.enumerate() {
        if property.class.get() != PropertyClass::Unread || property.name == "Checksum" {
            continue;
        }
        let Some(value) = property.value() else {
            continue;
        };
        let text = values.property(value, index + 1, || Ok(property.location.position()))?;
        property.class.set(PropertyClass::Kept);
        budget.push(
            properties,
            DesignProperty {
                name: budget.keep(&property.name)?,
                text,
            },
        )?;
    }
    Ok(())
}

fn control_kind(kind: &str) -> bool {
    // Measured as controls in synthetic6, except Chart, Edge, EmptyCell and ModernChart,
    // which were measured as controls only in the public sample (EmptyCell defaults appear in synthetic6).
    matches!(
        kind,
        "Attachment"
            | "BoundObjectFrame"
            | "Chart"
            | "CheckBox"
            | "ComboBox"
            | "CommandButton"
            | "CustomControl"
            | "Edge"
            | "EmptyCell"
            | "Image"
            | "Label"
            | "Line"
            | "ListBox"
            | "ModernChart"
            | "NavigationButton"
            | "NavigationControl"
            | "OptionButton"
            | "OptionGroup"
            | "Page"
            | "PageBreak"
            | "Rectangle"
            | "Subform"
            | "Tab"
            | "TextBox"
            | "ToggleButton"
            | "UnboundObjectFrame"
            | "WebBrowser"
    )
}

fn section_kind(kind: &str, is_report: bool) -> bool {
    matches!(
        kind,
        "FormHeader" | "Section" | "FormFooter" | "PageHeader" | "PageFooter"
    ) || (is_report && matches!(kind, "BreakHeader" | "BreakFooter"))
}

fn inside_unnamed_blocks<'a>(
    budget: &Budget,
    tree: &'a Tree,
    owner: BlockId,
    mark_read: bool,
) -> Result<Vec<(BlockId, &'a str)>, Spent> {
    let mut blocks = Vec::new();
    for id in tree.blocks[owner].children(budget)? {
        let block = &tree.blocks[id];
        if !matches!(block.kind, BlockKind::Anonymous) {
            continue;
        }
        if mark_read {
            block.represented.set(true);
        }
        for id in block.children(budget)? {
            if let BlockKind::Typed(kind) = &tree.blocks[id].kind {
                blocks.push((id, kind.as_str()));
            }
        }
    }
    Ok(blocks)
}

enum RowSourceRead {
    Statement,
    List,
    Unknown(UndecidedCause),
}

fn row_source_read(block: &Block, kind: &str, budget: &Budget) -> Result<RowSourceRead, Spent> {
    let mut integers = block.named_properties(budget, "RowSourceTypeInt")?;
    let first = integers.next();
    let integer = first.map(|property| property.value().unwrap_or_default());
    // Measured with Access 2026-12-19: all four tested kinds reject quoted type integers.
    let mut quoted = first.is_some_and(Property::was_quoted);
    let mut integers_agree = matches!(integer, None | Some("0" | "1" | "10"));
    for copy in integers {
        quoted |= copy.was_quoted();
        integers_agree = integers_agree && copy.value() == integer;
    }

    let list = integer == Some("1");
    let mut has_text = false;
    let mut text_agrees = true;
    for property in block.named_properties(budget, "RowSourceType")? {
        has_text = true;
        text_agrees &= property.value().is_some_and(|value| {
            value.eq_ignore_ascii_case("Value List")
                || (!list
                    && (value.eq_ignore_ascii_case("Table/Query")
                        || value.eq_ignore_ascii_case("Field List")))
        });
    }
    if quoted {
        return Ok(RowSourceRead::Unknown(
            UndecidedCause::QuotedRowSourceTypeInt,
        ));
    }
    if !integers_agree {
        return Ok(RowSourceRead::Unknown(
            UndecidedCause::InvalidRowSourceTypeInt,
        ));
    }
    Ok(match (kind, text_agrees, list, has_text) {
        // Measured with Access 2026-12-19: modern charts reject type text, not a bare number.
        ("ModernChart", _, _, false) => RowSourceRead::Statement,
        ("ModernChart", _, _, true) => {
            RowSourceRead::Unknown(UndecidedCause::UnresolvedRowSourceType)
        }
        (_, true, false, _) => RowSourceRead::Statement,
        // Measured with Access 2026-12-19: list boxes and combo boxes skip confirmed lists.
        ("ListBox" | "ComboBox", true, true, true) => RowSourceRead::List,
        // Measured with Access 2026-12-19: older chart trials did not demonstrate list handling.
        _ => RowSourceRead::Unknown(UndecidedCause::UnresolvedRowSourceType),
    })
}

fn read_controls(
    tree: &Tree,
    section: BlockId,
    section_index: usize,
    design: &mut Design,
    values: &mut Values<'_, '_>,
) -> Result<(), Spent> {
    let budget = values.budget();
    let children = inside_unnamed_blocks(budget, tree, section, true)?;
    budget.step(2 * children.len() as u64)?;
    let mut stack: Vec<_> = children
        .into_iter()
        .map(|(id, kind)| (id, kind, None))
        .collect();
    stack.reverse();
    while let Some((id, kind, parent)) = stack.pop() {
        budget.step(1)?;
        let block = &tree.blocks[id];
        if !control_kind(kind) {
            continue;
        }
        let Some(control) = block.nonempty_text(budget, "Name")? else {
            continue;
        };
        let row_source = block.nonempty_text(budget, "RowSource")?;
        let row_source_read = row_source_read(block, kind, budget)?;
        check_case_variants(
            block,
            [
                ("RowSource", UndecidedCause::RowSourceCase),
                ("RowSourceType", UndecidedCause::RowSourceTypeCase),
                ("RowSourceTypeInt", UndecidedCause::RowSourceTypeIntCase),
            ],
            values,
        )?;
        let order = design.controls.len();
        read_events(
            tree,
            id,
            Some(EventOwner::Control(order)),
            &mut design.events,
            values,
        )?;
        budget.push(
            &mut design.controls,
            Control {
                section: section_index,
                kind: budget.keep(kind)?,
                name: budget.keep(control)?,
                has_picture_data: kind == "Image"
                    && (block.declares(budget, "PictureData")?
                        || block.children(budget)?.any(|child| matches!(&tree.blocks[child].kind,
                            BlockKind::Value { name, hex_bytes: 1.., .. } if matches!(name.as_str(), "ImageData" | "PictureData")))),
                parent,
                control_source: values.optional(
                    block.nonempty_text(budget, "ControlSource")?,
                    "control source",
                )?,
                row_source: {
                    match row_source_read {
                        RowSourceRead::Statement => {
                            check_statements(
                                block,
                                "RowSource",
                                UndecidedCause::AmbiguousRowSource,
                                values,
                            )?;
                        }
                        read => {
                            if let RowSourceRead::Unknown(cause) = read {
                                values.observe_undecided(cause)?;
                            }
                            for property in block.named_properties(budget, "RowSource")? {
                                property.statement_visited.set(true);
                            }
                        }
                    }
                    values.optional(row_source, "row source")?
                },
                source_object: values.optional(
                    block.nonempty_text(budget, "SourceObject")?,
                    "source object",
                )?,
                link_child_fields: values.optional(
                    block.nonempty_text(budget, "LinkChildFields")?,
                    "link child fields",
                )?,
                link_master_fields: values.optional(
                    block.nonempty_text(budget, "LinkMasterFields")?,
                    "link master fields",
                )?,
                left: block.number(budget, "Left")?,
                top: block.number(budget, "Top")?,
                width: block.number(budget, "Width")?,
                height: block.number(budget, "Height")?,
                properties: keep_properties(block, values)?,
            },
        )?;
        let start = stack.len();
        let children = inside_unnamed_blocks(budget, tree, id, true)?;
        budget.step(2 * children.len() as u64)?;
        stack.extend(
            children
                .into_iter()
                .map(|(child, kind)| (child, kind, Some(order))),
        );
        // start was the length before appending, so it is still within the stack.
        stack[start..].reverse();
    }
    Ok(())
}

fn read_events(
    tree: &Tree,
    id: BlockId,
    on: Option<EventOwner>,
    events: &mut KeptList<Event>,
    values: &mut Values<'_, '_>,
) -> Result<(), Spent> {
    let budget = values.budget();
    let mut listed = BTreeSet::new();
    let block = &tree.blocks[id];
    let mut embedded = BTreeMap::new();
    for id in block.children(budget)? {
        if let BlockKind::Value { name, .. } = &tree.blocks[id].kind
            && let Some(event) = name.strip_suffix("EmMacro")
            && event_name(event)
        {
            budget.ordered_probe(embedded.len(), event.len())?;
            embedded.entry(event).or_insert(id);
        }
    }
    for property in block.properties(budget)? {
        if property.class.get() == PropertyClass::Unhandled {
            continue;
        }
        let event = property.name.as_str();
        budget.ordered_probe(listed.len(), event.len())?;
        if listed.contains(event) {
            property.class.set(PropertyClass::Unhandled);
            continue;
        }
        let Some(value) = property.value().filter(|value| !value.is_empty()) else {
            continue;
        };
        if !event_name(event) {
            continue;
        }
        let handler = match value {
            "[Event Procedure]" => EventHandler::Code,
            "[Embedded Macro]" => {
                budget.ordered_probe(embedded.len(), event.len())?;
                embedded
                    .remove(event)
                    .map(|id| crate::macro_steps::handler(tree, id, values))
                    .transpose()?
                    .unwrap_or_else(|| EventHandler::EmbeddedMacro {
                        actions: KeptList::default(),
                        steps: KeptList::default(),
                    })
            }
            value => {
                if value.starts_with('=') {
                    EventHandler::Expression {
                        expression: values.keep(value, "event expression")?,
                    }
                } else {
                    EventHandler::Macro {
                        name: values.keep(value, "event macro name")?,
                    }
                }
            }
        };
        property.class.set(PropertyClass::Interpreted);
        budget.ordered_probe(listed.len(), event.len())?;
        listed.insert(event);
        budget.push(
            events,
            Event {
                on,
                event: budget.keep(event)?,
                handler,
            },
        )?;
    }
    for id in block.children(budget)? {
        if let BlockKind::Value { name, .. } = &tree.blocks[id].kind
            && let Some(event) = name.strip_suffix("EmMacro")
            && event_name(event)
        {
            budget.ordered_probe(listed.len(), event.len())?;
            if !listed.insert(event) {
                continue;
            }
            budget.push(
                events,
                Event {
                    on,
                    event: budget.keep(event)?,
                    handler: crate::macro_steps::handler(tree, id, values)?,
                },
            )?;
        }
    }
    Ok(())
}

fn event_name(name: &str) -> bool {
    ["On", "Before", "After"].iter().any(|prefix| {
        name.strip_prefix(prefix)
            .and_then(|suffix| suffix.chars().next())
            .is_some_and(char::is_uppercase)
    })
}
