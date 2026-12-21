//! Finishing columns and hand-offs (`--finishing-columns`): what a blocked worksheet needs to
//! be finished by hand against the deployed model.
//!
//! This runs after everything else is planned, on the finished plan: it adds hidden copies of
//! staged columns ([`ModelColumn::finishing`]) and, for each blocked worksheet, its hand-off
//! ([`WorksheetPlan::finishing`]) and a blocker for each relationship the hand-off cannot
//! state. It changes no planned query, no template, no column a planned query reads and no row
//! of a model table, so a plan with finishing columns and one without differ only by what this
//! adds. A run that deploys one model for several plans (its scenarios) plans them without
//! finishing columns and adds them once, on the union of their designs ([`add_jointly`]), so
//! that a name is decided once for the model it is deployed in.
//!
//! - A finishing column is a copy of a staged column, in the model table of its staged table.
//!   A staged table with no model table gets one (no row filters, no relationships). Columns
//!   the model already copies are not copied again: the hand-off names the existing column.
//!   Beside a copy of a staged time stamp holding values the model's date-time type rounds
//!   (`offGridCount` above 0), the hidden column of its exact microseconds is added too
//!   ([`ColumnDefinition::Microseconds`]), and the hand-off names it.
//! - A finishing column's name is the field's label, made unique against the table's columns,
//!   the table's name, the names reserved for queries, and every name a query of the plan
//!   defines (a measure or a level-of-detail value), so that no query can collide with it.
//! - A blocked worksheet reads the staged columns of the physical fields it reaches (through
//!   its shelves, filters, actions and the calculations they depend on), and the keys of the
//!   relationships connecting the staged tables they are in.
//! - The hand-off states, from the workbook as written: every column read and where it is (or
//!   why it is not in the model), every calculation with its formula, the parameters with
//!   their saved values, the relationships, the filters with where they are already applied,
//!   and the shelves. Nothing is inferred.
//! - A relationship whose ends do not pair part by part (a different number of key parts at
//!   each end, or none) is stated as no join: the worksheet gets a blocker naming its two
//!   tables (`multipleTables:keyPartCounts`), after its own blockers, so that its first reason
//!   is the planner's. So is a relationship with a key field the model has no field for
//!   (`multipleTables:keyFieldUnknown`).

use std::collections::{BTreeMap, BTreeSet};

use rfm_ir::NodeId;
use rfm_ir::plan::{
    Blocker, ColumnDefinition, ColumnRef, DataPlan, Finishing, FinishingDerived, FinishingEquality,
    FinishingFilter, FinishingJoin, FinishingKey, FinishingParameter, FinishingRead,
    FinishingShelf, ModelColumn, ModelTable, PhysicalDesign, WorksheetPlan,
};
use rfm_ir::semantic::{Field, FieldKind, SemanticModel, WorksheetSemantics};

use super::design::{Design, clean_name, unbracket, unique};
use super::options::FinishingColumns;
use crate::blockers as b;
use crate::expr::field_label;
use crate::names::{BoundColumn, BoundRelationship, NameMap, SourceBinding};

/// Adds the finishing columns `mode` asks for to `plan`'s designs and a hand-off to each of
/// its blocked worksheets. Nothing at [`FinishingColumns::None`].
pub(super) fn add(
    model: &SemanticModel,
    names: &NameMap,
    mode: FinishingColumns,
    plan: &mut DataPlan,
) {
    if mode == FinishingColumns::None {
        return;
    }
    let defined = defined_names(plan);
    let DataPlan {
        designs,
        worksheets,
        ..
    } = plan;
    add_columns(model, names, mode, &defined, designs, worksheets);
    add_hand_offs(model, names, designs, worksheets);
}

/// The finishing columns of several plans of one workbook that deploy one model (one plan per
/// scenario of a run, each planned at [`FinishingColumns::None`]), added once to `designs`, the
/// union of their designs that the run deploys, with a hand-off for each blocked worksheet of
/// each plan against it.
///
/// Planning each scenario's finishing columns on its own and merging them afterwards would name
/// them per scenario: a table only finishing creates could take, in one scenario, the name of
/// another scenario's table, and a merge that resolves the clash renames what a hand-off
/// already names. Here every name is decided once, against every table and column of the run's
/// model and every name any of the plans' queries define (and those of `also`, plans whose
/// query texts the run also sends, such as the saved state's modules); nothing is renamed
/// afterwards, so each hand-off names a column the deployed model holds. With one plan and no
/// `also`, the result is what [`crate::plan_with`] makes at `mode`. The caller deploys
/// `designs` and should write it as each plan's designs.
pub fn add_jointly(
    names: &NameMap,
    mode: FinishingColumns,
    plans: &mut [(&SemanticModel, &mut DataPlan)],
    also: &[&DataPlan],
    designs: &mut Vec<PhysicalDesign>,
) {
    if mode == FinishingColumns::None {
        return;
    }
    let mut defined = BTreeSet::new();
    for plan in plans.iter().map(|(_, p)| &**p).chain(also.iter().copied()) {
        defined.extend(defined_names(plan));
    }
    // The planner adds finishing columns to the model with its actions' filters.
    let models: Vec<std::borrow::Cow<'_, SemanticModel>> = plans
        .iter()
        .map(|&(model, _)| super::actions::with_action_filters(model))
        .collect();
    for ((_, plan), model) in plans.iter().zip(&models) {
        add_columns(model, names, mode, &defined, designs, &plan.worksheets);
    }
    for ((_, plan), model) in plans.iter_mut().zip(&models) {
        add_hand_offs(model, names, designs, &mut plan.worksheets);
    }
}

/// The finishing columns `mode` asks for `worksheets`, added to `designs`; their names avoid
/// `defined` (lower-cased).
fn add_columns(
    model: &SemanticModel,
    names: &NameMap,
    mode: FinishingColumns,
    defined: &BTreeSet<String>,
    designs: &mut Vec<PhysicalDesign>,
    worksheets: &[WorksheetPlan],
) {
    let fields: BTreeMap<(&str, &str), &Field> = model
        .fields
        .iter()
        .map(|f| ((f.datasource.as_str(), f.name.as_str()), f))
        .collect();
    // By id, without assuming the model's worksheets are in id order (the planner does not).
    let sheets: BTreeMap<&NodeId, &WorksheetSemantics> =
        model.worksheets.iter().map(|w| (&w.id, w)).collect();
    // (data source, relation) → field name → the field's id.
    let mut wanted: BTreeMap<(String, String), BTreeMap<String, Option<NodeId>>> = BTreeMap::new();
    match mode {
        FinishingColumns::None => {}
        FinishingColumns::Blocked => {
            for w in worksheets.iter().filter(|w| is_blocked(w)) {
                let Some(ws) = sheets.get(&w.worksheet) else {
                    continue;
                };
                for (datasource, name, column) in staged_reads(model, names, ws) {
                    wanted
                        .entry((datasource.to_owned(), column.relation.clone()))
                        .or_default()
                        .insert(
                            name.to_owned(),
                            fields.get(&(datasource, name)).map(|f| f.id.clone()),
                        );
                }
            }
        }
        FinishingColumns::All => {
            for ds in &model.datasources {
                let Some(binding) = names.sources.get(&ds.name) else {
                    continue;
                };
                for (name, column) in &binding.fields {
                    if copyable(column).is_ok() {
                        wanted
                            .entry((ds.name.clone(), column.relation.clone()))
                            .or_default()
                            .insert(
                                name.clone(),
                                fields
                                    .get(&(ds.name.as_str(), name.as_str()))
                                    .map(|f| f.id.clone()),
                            );
                    }
                }
            }
        }
    }
    let order: Vec<&str> = model.datasources.iter().map(|d| d.name.as_str()).collect();
    for ((datasource, relation), columns) in &wanted {
        let Some(binding) = names.sources.get(datasource) else {
            continue;
        };
        let Some(bound) = binding.tables.iter().find(|t| &t.relation == relation) else {
            continue;
        };
        let Some((d, t)) = table_for(model, binding, datasource, relation, &order, designs) else {
            continue;
        };
        let table = &mut designs[d].tables[t];
        debug_assert_eq!(table.source_table, bound.delta_table);
        for (name, id) in columns {
            let column = &binding.fields[name];
            let Ok(value_type) = copyable(column) else {
                continue;
            };
            let copy = if let Some(existing) = table.columns.iter_mut().find(|c| copies(c, column))
            {
                if existing.finishing
                    && let Some(id) = id
                    && !existing.represents.contains(id)
                {
                    existing.represents.push(id.clone());
                    existing.represents.sort();
                }
                existing.name.clone()
            } else {
                let label = fields
                    .get(&(datasource.as_str(), name.as_str()))
                    .map_or_else(|| unbracket(name), |f| field_label(f));
                let base = clean_name(&label, "Column");
                let column_name = unique(&base, |n| name_taken(table, defined, n), " ");
                table.columns.push(ModelColumn {
                    name: column_name.clone(),
                    delta_name: column.delta_name.clone(),
                    value_type,
                    definition: ColumnDefinition::Copy {
                        column: column.delta_name.clone(),
                    },
                    represents: id.iter().cloned().collect(),
                    finishing: true,
                });
                column_name
            };
            if column.off_grid_count.is_some_and(|n| n > 0) {
                add_microseconds(table, binding, defined, column, &copy);
            }
        }
        table
            .columns
            .sort_by(|a, b| rank(a).cmp(&rank(b)).then_with(|| a.name.cmp(&b.name)));
    }
    // A table made for finishing columns that got none.
    for design in designs.iter_mut() {
        design.tables.retain(|t| !t.columns.is_empty());
    }
    designs.retain(|d| !d.tables.is_empty());
}

/// Whether `name` is taken for a finishing column of `table`: by a column of the table, the
/// table itself, a name reserved for queries, or a name a query defines (`defined`, lower-cased).
fn name_taken(table: &ModelTable, defined: &BTreeSet<String>, name: &str) -> bool {
    table
        .columns
        .iter()
        .any(|c| c.name.eq_ignore_ascii_case(name))
        || table.name.eq_ignore_ascii_case(name)
        || crate::dax::is_reserved_column(name)
        || defined.contains(&name.to_ascii_lowercase())
}

/// Beside `copy`, the model column copying the staged time stamp `column` whose values the
/// model's date-time type rounds, the hidden column of its exact microseconds
/// ([`ColumnDefinition::Microseconds`]), when the table has none: a finishing column named
/// `<copy> (microseconds)`, `<column>__us` in Delta.
fn add_microseconds(
    table: &mut ModelTable,
    binding: &SourceBinding,
    defined: &BTreeSet<String>,
    column: &BoundColumn,
    copy: &str,
) {
    let definition = ColumnDefinition::Microseconds {
        column: column.delta_name.clone(),
    };
    if table.columns.iter().any(|c| c.definition == definition) {
        return;
    }
    let name = unique(
        &format!("{copy} (microseconds)"),
        |n| name_taken(table, defined, n),
        " ",
    );
    let delta_name = unique(
        &format!("{}__us", column.delta_name),
        |n| {
            table
                .columns
                .iter()
                .any(|c| c.delta_name.eq_ignore_ascii_case(n))
                || binding
                    .fields
                    .values()
                    .any(|f| f.relation == column.relation && f.delta_name.eq_ignore_ascii_case(n))
        },
        "_",
    );
    table.columns.push(ModelColumn {
        name,
        delta_name,
        value_type: rfm_ir::plan::ScalarType::Integer,
        definition,
        represents: Vec::new(),
        finishing: true,
    });
}

/// A hand-off for each blocked worksheet of `worksheets`, against `designs`, and after the
/// worksheet's blockers one for each relationship its hand-off states no join for.
fn add_hand_offs(
    model: &SemanticModel,
    names: &NameMap,
    designs: &[PhysicalDesign],
    worksheets: &mut [WorksheetPlan],
) {
    let fields: BTreeMap<(&str, &str), &Field> = model
        .fields
        .iter()
        .map(|f| ((f.datasource.as_str(), f.name.as_str()), f))
        .collect();
    let sheets: BTreeMap<&NodeId, &WorksheetSemantics> =
        model.worksheets.iter().map(|w| (&w.id, w)).collect();
    for w in worksheets.iter_mut().filter(|w| is_blocked(w)) {
        let Some(ws) = sheets.get(&w.worksheet) else {
            continue;
        };
        let (finishing, refused) = hand_off(model, names, &fields, designs, ws);
        w.finishing = Some(finishing);
        // Appended, not sorted in, so that the worksheet's first reason stays the planner's.
        for blocker in refused {
            if !w.blockers.contains(&blocker) {
                w.blockers.push(blocker);
            }
        }
    }
}

/// Whether a worksheet of the plan is blocked: no query, and a blocker saying why.
fn is_blocked(w: &WorksheetPlan) -> bool {
    w.query.is_none() && !w.blockers.is_empty()
}

/// Whether `field` reads a parameter, directly or through the fields it is built from.
fn reads_parameter(model: &SemanticModel, field: &Field) -> bool {
    let mut seen: BTreeSet<&NodeId> = BTreeSet::new();
    let mut stack: Vec<&NodeId> = field.depends_on.iter().collect();
    while let Some(id) = stack.pop() {
        if !seen.insert(id) {
            continue;
        }
        if let Some(f) = model.field(id) {
            if f.kind == FieldKind::Parameter {
                return true;
            }
            stack.extend(f.depends_on.iter());
        }
    }
    false
}

/// The order of model columns: copies, derived columns, finishing columns.
fn rank(column: &ModelColumn) -> u8 {
    if column.finishing {
        return 2;
    }
    u8::from(!matches!(column.definition, ColumnDefinition::Copy { .. }))
}

/// Whether `column` copies the staged column `bound`.
fn copies(column: &ModelColumn, bound: &BoundColumn) -> bool {
    matches!(&column.definition, ColumnDefinition::Copy { column } if *column == bound.delta_name)
}

/// The value type a copy of `column` has, or why the model cannot hold one.
fn copyable(column: &BoundColumn) -> Result<rfm_ir::plan::ScalarType, String> {
    if column.time_of_day {
        return Err(
            "it is a time of day, which staging stores as text and no query reads \
             (`columnType:time`)"
                .to_owned(),
        );
    }
    column
        .value_type
        .ok_or_else(|| format!("its staged type `{}` has no model type", column.delta_type))
}

/// The model table of `relation`'s staged table in `datasource`'s design, made (and its design,
/// when the data source has none) when there is none: `(design, table)` indexes into
/// `designs`.
fn table_for(
    model: &SemanticModel,
    binding: &SourceBinding,
    datasource: &str,
    relation: &str,
    order: &[&str],
    designs: &mut Vec<PhysicalDesign>,
) -> Option<(usize, usize)> {
    let bound = binding.tables.iter().find(|t| t.relation == relation)?;
    if let Some(d) = designs.iter().position(|d| d.datasource == datasource)
        && let Some(t) = designs[d]
            .tables
            .iter()
            .position(|t| t.source_table == bound.delta_table)
    {
        return Some((d, t));
    }
    let mut one = binding.clone();
    one.tables.retain(|t| t.relation == relation);
    one.fields.retain(|_, c| c.relation == relation);
    let made = Design::new(model, datasource, &one)?;
    let tables: Vec<&ModelTable> = designs.iter().flat_map(|d| &d.tables).collect();
    // Model table names are unique across data sources; a name of `__` could clash with a
    // query's variables. A table of a join, which Tableau shows as one table under the data
    // source's caption, is named by its relation.
    let base = if binding.tables.len() > 1 && bound.logical_table.is_none() {
        unbracket(&bound.relation)
    } else {
        made.table
    };
    let base = clean_name(base.trim_start_matches('_'), "Data");
    let name = unique(
        &base,
        |n| tables.iter().any(|t| t.name.eq_ignore_ascii_case(n)),
        " ",
    );
    let delta_table = unique(
        &made.delta_table,
        |n| tables.iter().any(|t| t.delta_table.eq_ignore_ascii_case(n)),
        "_",
    );
    let table = ModelTable {
        name: name.clone(),
        source_table: made.source_table,
        delta_table,
        columns: Vec::new(),
        row_filters: Vec::new(),
        semi_joins: Vec::new(),
        lookups: Vec::new(),
    };
    let d = match designs.iter().position(|d| d.datasource == datasource) {
        Some(d) => d,
        None => {
            let position = |name: &str| order.iter().position(|o| *o == name).unwrap_or(usize::MAX);
            let at = designs
                .iter()
                .position(|d| position(&d.datasource) > position(datasource))
                .unwrap_or(designs.len());
            designs.insert(
                at,
                PhysicalDesign {
                    datasource: datasource.to_owned(),
                    tables: Vec::new(),
                    relationships: Vec::new(),
                },
            );
            at
        }
    };
    let tables = &mut designs[d].tables;
    tables.push(table);
    tables.sort_by(|a, b| a.name.cmp(&b.name));
    let t = tables.iter().position(|t| t.name == name)?;
    Some((d, t))
}

/// Every name a query of the plan defines on a model table (a measure, or a level-of-detail
/// value), lower-cased: in the saved queries, and in every query text the plan holds (module
/// templates, fused queries, requests), as `MEASURE 'T'[name]`.
fn defined_names(plan: &DataPlan) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let value = serde_json::to_value(plan).unwrap_or(serde_json::Value::Null);
    collect_names(&value, &mut out);
    out
}

fn collect_names(value: &serde_json::Value, out: &mut BTreeSet<String>) {
    match value {
        serde_json::Value::Object(map) => {
            if map.get("table").is_some_and(serde_json::Value::is_string) {
                for key in ["measures", "lods"] {
                    for item in map
                        .get(key)
                        .and_then(serde_json::Value::as_array)
                        .into_iter()
                        .flatten()
                    {
                        if let Some(name) = item.get("name").and_then(serde_json::Value::as_str) {
                            out.insert(name.to_ascii_lowercase());
                        }
                    }
                }
            }
            for v in map.values() {
                collect_names(v, out);
            }
        }
        serde_json::Value::Array(items) => {
            for v in items {
                collect_names(v, out);
            }
        }
        serde_json::Value::String(text) => {
            for name in measures_in(text) {
                out.insert(name.to_ascii_lowercase());
            }
        }
        _ => {}
    }
}

/// The names of the measures a DAX text defines (`MEASURE 'T'[name]`, `MEASURE T[name]`),
/// with `]]` decoded.
fn measures_in(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find("MEASURE ") {
        rest = &rest[at + "MEASURE ".len()..];
        let mut chars = rest.char_indices().peekable();
        // The table: quoted with `''` for a quote, or bare up to `[`.
        let mut open = None;
        if rest.starts_with('\'') {
            chars.next();
            while let Some((_, c)) = chars.next() {
                if c == '\'' {
                    if chars.peek().is_some_and(|(_, n)| *n == '\'') {
                        chars.next();
                    } else {
                        break;
                    }
                }
            }
            if let Some(&(i, '[')) = chars.peek() {
                open = Some(i);
            }
        } else {
            open = rest
                .find('[')
                .filter(|i| !rest[..*i].contains(char::is_whitespace));
        }
        let Some(open) = open else {
            continue;
        };
        let mut name = String::new();
        let mut inner = rest[open + 1..].chars().peekable();
        let mut closed = false;
        while let Some(c) = inner.next() {
            if c == ']' {
                if inner.peek() == Some(&']') {
                    inner.next();
                    name.push(']');
                } else {
                    closed = true;
                    break;
                }
            } else {
                name.push(c);
            }
        }
        if closed {
            out.push(name);
        }
    }
    out
}

/// The staged columns a worksheet reads: those of the physical fields it reaches that the
/// model can hold, and the keys of the relationships connecting their staged tables.
fn staged_reads<'a>(
    model: &'a SemanticModel,
    names: &'a NameMap,
    ws: &WorksheetSemantics,
) -> Vec<(&'a str, &'a str, &'a BoundColumn)> {
    let mut out = Vec::new();
    let mut relations: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for field in reached(model, ws) {
        if field.kind != FieldKind::Physical {
            continue;
        }
        let Some((name, column)) = names
            .sources
            .get(&field.datasource)
            .and_then(|b| b.fields.get_key_value(&field.name))
        else {
            continue;
        };
        if copyable(column).is_ok() {
            out.push((field.datasource.as_str(), name.as_str(), column));
            relations
                .entry(field.datasource.as_str())
                .or_default()
                .insert(column.relation.as_str());
        }
    }
    for (datasource, read) in relations {
        let binding = &names.sources[datasource];
        for r in connecting(binding, &read) {
            for key in [&r.first, &r.second] {
                for field in key.parts.iter().flat_map(crate::names::KeyPart::fields) {
                    if let Some((name, column)) = binding.fields.get_key_value(&field)
                        && copyable(column).is_ok()
                    {
                        out.push((datasource, name.as_str(), column));
                    }
                }
            }
        }
    }
    out
}

/// The fields a worksheet reaches, in id order.
fn reached<'a>(model: &'a SemanticModel, ws: &WorksheetSemantics) -> Vec<&'a Field> {
    ws.reaches.iter().filter_map(|id| model.field(id)).collect()
}

/// The relationships (of one equality) that connect the staged tables `read`: the smallest
/// part of the data source's relationship tree that joins them, found by removing, while
/// there is one, a relationship to a table no column is read from and no other relationship
/// reaches.
fn connecting<'b>(binding: &'b SourceBinding, read: &BTreeSet<&str>) -> Vec<&'b BoundRelationship> {
    let mut kept: Vec<&BoundRelationship> = binding.relationships.iter().collect();
    loop {
        let degree = |relation: &str, kept: &[&BoundRelationship]| {
            kept.iter()
                .filter(|r| r.first.relation == relation || r.second.relation == relation)
                .count()
        };
        let leaf = kept.iter().position(|r| {
            [&r.first.relation, &r.second.relation]
                .into_iter()
                .any(|end| !read.contains(end.as_str()) && degree(end, &kept) == 1)
        });
        match leaf {
            Some(i) => {
                kept.remove(i);
            }
            None => break,
        }
    }
    kept
}

/// The model column copying the staged column `column` of `datasource`, in the finished
/// designs.
fn model_copy(
    designs: &[PhysicalDesign],
    binding: &SourceBinding,
    datasource: &str,
    column: &BoundColumn,
) -> Option<ColumnRef> {
    model_column(designs, binding, datasource, column, |c| copies(c, column))
}

/// The model column of the exact microseconds of the staged time stamp `column` of
/// `datasource` ([`ColumnDefinition::Microseconds`]), in the finished designs.
fn model_microseconds(
    designs: &[PhysicalDesign],
    binding: &SourceBinding,
    datasource: &str,
    column: &BoundColumn,
) -> Option<ColumnRef> {
    model_column(
        designs,
        binding,
        datasource,
        column,
        |c| matches!(&c.definition, ColumnDefinition::Microseconds { column: d } if *d == column.delta_name),
    )
}

/// The first model column `is` accepts in the model table of `column`'s staged table.
fn model_column(
    designs: &[PhysicalDesign],
    binding: &SourceBinding,
    datasource: &str,
    column: &BoundColumn,
    is: impl Fn(&ModelColumn) -> bool,
) -> Option<ColumnRef> {
    let delta_table = &binding
        .tables
        .iter()
        .find(|t| t.relation == column.relation)?
        .delta_table;
    designs
        .iter()
        .filter(|d| d.datasource == datasource)
        .flat_map(|d| &d.tables)
        .filter(|t| &t.source_table == delta_table)
        .find_map(|t| {
            t.columns.iter().find(|c| is(c)).map(|c| ColumnRef {
                table: t.name.clone(),
                column: c.name.clone(),
            })
        })
}

/// The two tables a relationship relates, by the captions of their logical tables (their staged
/// relations when they have none): "`Sales` and `Targets`".
fn related_tables(binding: &SourceBinding, r: &BoundRelationship) -> String {
    let caption = |relation: &str| {
        binding
            .tables
            .iter()
            .find(|t| t.relation == relation)
            .and_then(|t| t.logical_table.clone())
            .unwrap_or_else(|| relation.to_owned())
    };
    format!(
        "`{}` and `{}`",
        caption(&r.first.relation),
        caption(&r.second.relation)
    )
}

/// A blocked worksheet's hand-off, against the finished designs, and a blocker for each
/// relationship connecting the staged tables it reads that the hand-off states no join for.
fn hand_off(
    model: &SemanticModel,
    names: &NameMap,
    fields: &BTreeMap<(&str, &str), &Field>,
    designs: &[PhysicalDesign],
    ws: &WorksheetSemantics,
) -> (Finishing, Vec<Blocker>) {
    let mut reads = Vec::new();
    let mut derived = Vec::new();
    let mut parameters = Vec::new();
    let mut relations: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for field in reached(model, ws) {
        let caption = field_label(field);
        match field.kind {
            FieldKind::Physical => {
                let binding = names.sources.get(&field.datasource);
                let found = binding.and_then(|b| b.fields.get(&field.name).map(|c| (b, c)));
                let mut exact = None;
                let (column, value_type, absent) = match found {
                    None if binding.is_none() => (
                        None,
                        None,
                        Some("its data source has no staged copy".to_owned()),
                    ),
                    None => (
                        None,
                        None,
                        Some("the staged copy has no column for it".to_owned()),
                    ),
                    Some((binding, bound)) => match copyable(bound) {
                        Err(why) => (None, None, Some(why)),
                        Ok(t) => {
                            relations
                                .entry(field.datasource.as_str())
                                .or_default()
                                .insert(bound.relation.as_str());
                            match model_copy(designs, binding, &field.datasource, bound) {
                                Some(c) => {
                                    exact = model_microseconds(
                                        designs,
                                        binding,
                                        &field.datasource,
                                        bound,
                                    );
                                    (Some(c), Some(t), None)
                                }
                                None => {
                                    (None, None, Some("the model holds no copy of it".to_owned()))
                                }
                            }
                        }
                    },
                };
                reads.push(FinishingRead {
                    field: field.id.clone(),
                    caption,
                    column,
                    value_type,
                    exact,
                    absent,
                });
            }
            FieldKind::Parameter => parameters.push(FinishingParameter {
                field: field.id.clone(),
                caption,
                value: model.parameter(&field.id).and_then(|p| p.value.clone()),
            }),
            kind if kind.is_generated() => {}
            kind => {
                // A column stands for a field in a query, which is not always the field's row
                // value: a rule may plan a calculation on a parameter as a filter and a group-by
                // of another column. Only a derived column of a field that reads no parameter
                // computes the formula itself.
                let column = designs
                    .iter()
                    .filter(|d| d.datasource == field.datasource && !reads_parameter(model, field))
                    .flat_map(|d| d.tables.iter().map(move |t| (t, &t.columns)))
                    .flat_map(|(t, columns)| columns.iter().map(move |c| (t, c)))
                    .filter(|(_, c)| {
                        !c.finishing
                            && matches!(c.definition, ColumnDefinition::Derived { .. })
                            && c.represents.contains(&field.id)
                    })
                    .map(|(t, c)| ColumnRef {
                        table: t.name.clone(),
                        column: c.name.clone(),
                    })
                    .next();
                let mut depends_on = field.depends_on.clone();
                depends_on.sort();
                derived.push(FinishingDerived {
                    field: field.id.clone(),
                    caption,
                    kind,
                    formula: field.calc.as_ref().map(|c| c.formula.clone()),
                    level: field.calc.as_ref().and_then(|c| c.level),
                    grouping: field.grouping.clone(),
                    set: field.set.clone(),
                    depends_on,
                    column,
                });
            }
        }
    }
    let mut joins = Vec::new();
    let mut refused = Vec::new();
    for (datasource, read) in &relations {
        let binding = &names.sources[*datasource];
        for r in connecting(binding, read) {
            let counts = (r.first.parts.len(), r.second.parts.len());
            if counts.0 != counts.1 || counts.0 == 0 {
                let tables = related_tables(binding, r);
                let why = if counts == (0, 0) {
                    format!("the relationship between {tables} has no key parts")
                } else {
                    format!(
                        "the ends of the relationship between {tables} have {} and {} key parts, \
                         which do not pair one to one",
                        counts.0, counts.1
                    )
                };
                refused.push(
                    b::MULTIPLE_TABLES
                        .member("keyPartCounts")
                        .at(None, format!("{why}: the hand-off states no join for it")),
                );
                continue;
            }
            // A key field the model has no field for is an `Err` of its name.
            let part = |p: &crate::names::KeyPart| match p {
                crate::names::KeyPart::Field { field: name, .. } => {
                    let Some(field) = fields.get(&(*datasource, name.as_str())) else {
                        return Err(name.clone());
                    };
                    let column = binding
                        .fields
                        .get(name)
                        .and_then(|c| model_copy(designs, binding, datasource, c));
                    Ok(FinishingKey {
                        field: Some(field.id.clone()),
                        caption: field_label(field),
                        column,
                    })
                }
                crate::names::KeyPart::Formula { formula } => Ok(FinishingKey {
                    field: None,
                    caption: formula.clone(),
                    column: None,
                }),
            };
            let key = |k: &crate::names::RelationshipKey| -> Result<Vec<FinishingKey>, String> {
                k.parts.iter().map(part).collect()
            };
            let (firsts, seconds) = match (key(&r.first), key(&r.second)) {
                (Ok(firsts), Ok(seconds)) => (firsts, seconds),
                (Err(name), _) | (_, Err(name)) => {
                    let tables = related_tables(binding, r);
                    refused.push(b::MULTIPLE_TABLES.member("keyFieldUnknown").at(
                        None,
                        format!(
                            "a key of the relationship between {tables} is `{name}`, which no \
                             field of the data source names: the hand-off states no join for it"
                        ),
                    ));
                    continue;
                }
            };
            // The model table of an end: its key column's, or its staged table's model table
            // when every part is a calculation. `None` when a field of the key is not in the
            // model.
            let table = |end: &crate::names::RelationshipKey, parts: &[FinishingKey]| {
                if parts
                    .iter()
                    .any(|p| p.field.is_some() && p.column.is_none())
                {
                    return None;
                }
                parts
                    .iter()
                    .find_map(|p| p.column.as_ref().map(|c| c.table.clone()))
                    .or_else(|| {
                        designs
                            .iter()
                            .filter(|d| d.datasource == *datasource)
                            .flat_map(|d| &d.tables)
                            .find(|t| t.source_table == end.delta_table)
                            .map(|t| t.name.clone())
                    })
            };
            let in_model = match (table(&r.first, &firsts), table(&r.second, &seconds)) {
                (Some(a), Some(b)) => designs
                    .iter()
                    .filter(|d| d.datasource == *datasource)
                    .flat_map(|d| &d.relationships)
                    .any(|rel| {
                        (rel.from.table == a && rel.to.table == b)
                            || (rel.from.table == b && rel.to.table == a)
                    }),
                _ => false,
            };
            let mut equalities = firsts.into_iter().zip(seconds);
            // Never empty: the counts above refuse a relationship with no key parts.
            if let Some((first, second)) = equalities.next() {
                joins.push(FinishingJoin {
                    first,
                    second,
                    further: equalities
                        .map(|(first, second)| FinishingEquality { first, second })
                        .collect(),
                    in_model,
                });
            }
        }
    }
    let filters = ws
        .filters
        .iter()
        .filter_map(|id| model.filter(id))
        .map(|f| {
            let field = f.field.field.as_ref().and_then(|id| model.field(id));
            FinishingFilter {
                filter: f.id.clone(),
                field: f.field.field.clone(),
                caption: field.map_or_else(|| unbracket(&f.field.reference.name), field_label),
                scope: f.scope.clone(),
                stage: f.stage,
                context: f.context,
                keeps: f.saved.clone().unwrap_or_else(|| f.kind.clone()),
                applied_in: designs
                    .iter()
                    .flat_map(|d| &d.tables)
                    .filter(|t| t.row_filters.iter().any(|r| r.filter == f.id))
                    .map(|t| t.name.clone())
                    .collect(),
            }
        })
        .collect();
    let shelves = ws
        .usages
        .iter()
        .map(|u| {
            let field = u.field.field.as_ref().and_then(|id| model.field(id));
            FinishingShelf {
                place: u.place.clone(),
                field: u.field.field.clone(),
                caption: field.map_or_else(|| unbracket(&u.field.reference.name), field_label),
                instance: u
                    .field
                    .instance
                    .as_ref()
                    .and_then(|id| model.instance(id))
                    .map_or_else(|| u.field.reference.name.clone(), |i| i.name.clone()),
            }
        })
        .collect();
    let finishing = Finishing {
        complete: reads.iter().all(|r| r.column.is_some()),
        reads,
        derived,
        parameters,
        joins,
        filters,
        shelves,
    };
    (finishing, refused)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn measure_names_in_query_texts() {
        let text = "DEFINE\n    MEASURE 'Sales ''24'[SUM(Amount)] =\n        1\n    MEASURE \
                    T[a ]] b] =\n        2\n    VAR x = \"MEASURE\"\n";
        assert_eq!(measures_in(text), ["SUM(Amount)", "a ] b"]);
    }
}
