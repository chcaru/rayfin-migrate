//! The parts of a brief that a hand-written query needs: the worksheet's definition as the
//! workbook holds it (shelves, marks, fields with their formulas, filters, parameters, sorts),
//! what the semantic model offers to read for its data source, and the query of the same data
//! source the tool planned nearest to it.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use rfm_ir::NodeId;
use rfm_ir::app::{AppInput, QueryModule};
use rfm_ir::plan::{ColumnDefinition, PhysicalDesign, ScalarType};
use rfm_ir::semantic::FIELD;
use rfm_ir::workbook::datasource::{Column, ColumnInstance};
use rfm_ir::workbook::reference::{PARAMETERS_DATASOURCE, unbracket};
use rfm_ir::workbook::worksheet::{Filter, GroupFilter, ShelfExpr, SortKind};
use rfm_ir::workbook::{
    Derivation, FieldRef, GroupFilterFunction, Parameter, SortDirection, Workbook, Worksheet,
};

use super::brief::{QUERIES, Redact, cell};

/// The most characters of one formula; longer formulas end with `…`.
const MAX_FORMULA: usize = 2000;

/// The workbook's fields as one worksheet reaches them.
struct Fields<'a> {
    workbook: &'a Workbook,
    columns: BTreeMap<(&'a str, &'a str), &'a Column>,
    instances: BTreeMap<(&'a str, &'a str), &'a ColumnInstance>,
}

impl<'a> Fields<'a> {
    fn new(workbook: &'a Workbook, worksheet: &'a Worksheet) -> Self {
        let mut columns = BTreeMap::new();
        let mut instances = BTreeMap::new();
        for d in &worksheet.dependencies {
            for c in &d.columns {
                columns.insert((d.datasource.as_str(), c.name.as_str()), c);
            }
            for i in &d.column_instances {
                instances.insert((d.datasource.as_str(), i.name.as_str()), i);
            }
        }
        for ds in &workbook.datasources {
            for c in &ds.columns {
                columns
                    .entry((ds.name.as_str(), c.name.as_str()))
                    .or_insert(c);
            }
            for i in &ds.column_instances {
                instances
                    .entry((ds.name.as_str(), i.name.as_str()))
                    .or_insert(i);
            }
        }
        Self {
            workbook,
            columns,
            instances,
        }
    }

    fn parameter(&self, name: &str) -> Option<&'a Parameter> {
        self.workbook.parameters.iter().find(|p| p.name == name)
    }

    fn column(&self, datasource: &str, name: &str) -> Option<&'a Column> {
        self.columns.get(&(datasource, name)).copied()
    }

    fn caption(&self, datasource: &str, name: &str) -> String {
        self.column(datasource, name)
            .and_then(|c| c.caption.clone())
            .unwrap_or_else(|| unbracket(name))
    }

    /// A field as a person reads it: a column's caption, a parameter's, or an instance's
    /// aggregation of its column (`SUM(Sales)`).
    fn label(&self, datasource: Option<&str>, field: &FieldRef) -> String {
        let ds = field.datasource.as_deref().or(datasource).unwrap_or("");
        if field.is_parameter() || ds == PARAMETERS_DATASOURCE {
            return self
                .parameter(&field.name)
                .and_then(|p| p.caption.clone())
                .unwrap_or_else(|| unbracket(&field.name));
        }
        if let Some(i) = self.instances.get(&(ds, field.name.as_str())) {
            let caption = self.caption(ds, &i.column);
            return match &i.derivation {
                None | Some(Derivation::None | Derivation::User) => caption,
                Some(d) => format!("{}({caption})", d.as_xml().to_uppercase()),
            };
        }
        if self.column(ds, &field.name).is_some() {
            return self.caption(ds, &field.name);
        }
        unbracket(&field.name).trim_start_matches(':').to_owned()
    }
}

/// The worksheet's definition: what a query must compute, as the workbook says it.
pub(crate) fn worksheet(out: &mut String, workbook: &Workbook, sheet: &Worksheet, r: &mut Redact) {
    let fields = Fields::new(workbook, sheet);
    let home = sheet
        .dependencies
        .iter()
        .find(|d| d.datasource != PARAMETERS_DATASOURCE)
        .map(|d| d.datasource.as_str());
    let _ = writeln!(
        out,
        "\n### What the worksheet `{}` computes\n\nFrom the workbook. Names in `[ ]` are \
         Tableau's own; the tables below give each one's caption.\n",
        sheet.name
    );
    let shelf = |expr: &Option<ShelfExpr>| {
        expr.as_ref().map_or_else(
            || "(empty)".to_owned(),
            |e| shelf_text(&fields, home, e, false),
        )
    };
    let _ = writeln!(out, "- Rows: {}", shelf(&sheet.rows.expr));
    let _ = writeln!(out, "- Columns: {}", shelf(&sheet.cols.expr));
    if sheet.aggregate_measures == Some(false) {
        out.push_str(
            "- Measures are not aggregated (Analysis > Aggregate Measures is off): one mark per \
             row of the data.\n",
        );
    }
    out.push_str("- Marks, one card per pane:\n");
    for (n, pane) in sheet.panes.iter().enumerate() {
        let mut parts: Vec<String> = Vec::new();
        for (axis, field) in [("x", &pane.x_axis), ("y", &pane.y_axis)] {
            if let Some(f) = field {
                parts.push(format!("on the {axis} axis of `{}`", fields.label(home, f)));
            }
        }
        let mut channels: BTreeMap<&str, Vec<String>> = BTreeMap::new();
        for e in &pane.encodings {
            channels
                .entry(e.channel.as_xml())
                .or_default()
                .push(format!("`{}`", fields.label(home, &e.field)));
        }
        for (channel, names) in channels {
            parts.push(format!("{channel} {}", names.join(", ")));
        }
        let _ = writeln!(
            out,
            "  {}. {}{}",
            n + 1,
            pane.mark.as_xml(),
            if parts.is_empty() {
                String::new()
            } else {
                format!(": {}", parts.join("; "))
            }
        );
    }
    columns(out, &fields, sheet, r);
    filters(out, &fields, workbook, sheet, home, r);
    parameters(out, &fields, sheet, r);
    sorts(out, &fields, sheet, home, r);
}

fn shelf_text(fields: &Fields<'_>, home: Option<&str>, expr: &ShelfExpr, inner: bool) -> String {
    let (operands, op) = match expr {
        ShelfExpr::Field { field } => return format!("`{}`", fields.label(home, field)),
        ShelfExpr::Concat { operands } => (operands, " + "),
        ShelfExpr::Cross { operands } => (operands, " × "),
        ShelfExpr::Nest { operands } => (operands, " / "),
    };
    let text: Vec<String> = operands
        .iter()
        .map(|o| shelf_text(fields, home, o, true))
        .collect();
    let text = text.join(op);
    if inner && operands.len() > 1 {
        format!("({text})")
    } else {
        text
    }
}

/// Every column the worksheet reaches, directly or through a formula, with each calculated
/// field's formula.
fn columns(out: &mut String, fields: &Fields<'_>, sheet: &Worksheet, r: &mut Redact) {
    let mut reached: Vec<&Column> = Vec::new();
    let mut seen: BTreeSet<(String, String)> = BTreeSet::new();
    let mut queue: Vec<(String, &Column)> = Vec::new();
    for d in &sheet.dependencies {
        if d.datasource == PARAMETERS_DATASOURCE {
            continue;
        }
        for c in &d.columns {
            queue.push((d.datasource.clone(), c));
        }
    }
    let mut at = 0;
    while let Some((ds, c)) = queue.get(at).cloned() {
        at += 1;
        if !seen.insert((ds.clone(), c.name.clone())) {
            continue;
        }
        reached.push(c);
        for f in c.formula().map(references).unwrap_or_default() {
            let fds = f.datasource.clone().unwrap_or_else(|| ds.clone());
            if fds == PARAMETERS_DATASOURCE {
                continue;
            }
            if let Some(next) = fields.column(&fds, &f.name) {
                queue.push((fds, next));
            }
        }
    }
    let (calcs, plain): (Vec<&Column>, Vec<&Column>) =
        reached.into_iter().partition(|c| c.formula().is_some());
    if !plain.is_empty() {
        out.push_str(
            "\nThe columns it reads:\n\n| Column | Caption | Type | Role |\n|---|---|---|---|\n",
        );
        for c in &plain {
            let _ = writeln!(
                out,
                "| `{}` | {} | {} | {} |",
                cell(&c.name),
                cell(c.caption.as_deref().unwrap_or("")),
                c.datatype.as_ref().map_or("", |t| t.as_xml()),
                c.role.as_ref().map_or("", |t| t.as_xml())
            );
        }
    }
    if !calcs.is_empty() {
        out.push_str("\nThe calculated fields it uses, with their formulas:\n");
        for c in &calcs {
            let formula = c.formula().unwrap_or_default();
            let mut text = r.formula(formula.trim());
            if text.chars().count() > MAX_FORMULA {
                text = text.chars().take(MAX_FORMULA - 1).collect::<String>() + "…";
            }
            let _ = writeln!(
                out,
                "\n- `{}` \"{}\" ({}, {}):\n\n  ```\n  {}\n  ```",
                c.name,
                c.caption.as_deref().unwrap_or(""),
                c.datatype.as_ref().map_or("", |t| t.as_xml()),
                c.role.as_ref().map_or("", |t| t.as_xml()),
                text.lines().collect::<Vec<_>>().join("\n  ")
            );
        }
    }
}

fn filters(
    out: &mut String,
    fields: &Fields<'_>,
    workbook: &Workbook,
    sheet: &Worksheet,
    home: Option<&str>,
    r: &mut Redact,
) {
    let used: BTreeSet<&str> = sheet
        .dependencies
        .iter()
        .map(|d| d.datasource.as_str())
        .collect();
    let mut all: Vec<(&str, Option<&str>, &Filter)> = Vec::new();
    for ds in workbook
        .datasources
        .iter()
        .filter(|d| used.contains(d.name.as_str()))
    {
        all.extend(
            ds.filters
                .iter()
                .map(|f| ("data source", Some(ds.name.as_str()), f)),
        );
        if let Some(e) = &ds.extract {
            all.extend(
                e.filters
                    .iter()
                    .map(|f| ("extract", Some(ds.name.as_str()), f)),
            );
        }
    }
    all.extend(sheet.filters.iter().map(|f| ("worksheet", home, f)));
    if all.is_empty() {
        out.push_str("\nNo filters.\n");
        return;
    }
    out.push_str(
        "\nThe filters, in the workbook's order. Tableau applies the extract's and the data \
         source's first, then context filters, then the others (dimension filters, a top N \
         among them), then measure filters.\n\n| # | Field | Where | Kind | Keeps |\n\
         |---|---|---|---|---|\n",
    );
    for (n, (place, ds, f)) in all.iter().enumerate() {
        let mut kind = vec![f.class.as_xml().to_owned()];
        if f.context {
            kind.push("context".into());
        }
        if f.from_action {
            kind.push("set by an action".into());
        }
        if f.shown_as_control {
            kind.push("shown as a control".into());
        }
        let _ = writeln!(
            out,
            "| {} | `{}` | {place} | {} | {} |",
            n + 1,
            cell(&fields.label(*ds, &f.field)),
            kind.join(", "),
            cell(&keeps(fields, *ds, f, r))
        );
    }
}

/// What a filter keeps, in words.
fn keeps(fields: &Fields<'_>, ds: Option<&str>, f: &Filter, r: &mut Redact) -> String {
    let mut parts: Vec<String> = Vec::new();
    if let Some(g) = &f.selection {
        parts.push(group(fields, ds, g, r));
    }
    if f.min.is_some() || f.max.is_some() {
        parts.push(format!(
            "from {} to {}",
            f.min.as_deref().map_or("any".into(), |v| r.literal(v)),
            f.max.as_deref().map_or("any".into(), |v| r.literal(v))
        ));
    }
    if let Some(d) = &f.relative_date {
        let mut text = format!(
            "relative dates: {} from {} to {}",
            d.period_type.as_deref().unwrap_or("period"),
            d.first_period.map_or("?".into(), |v| v.to_string()),
            d.last_period.map_or("?".into(), |v| v.to_string())
        );
        if let Some(anchor) = &d.anchor {
            let _ = write!(text, ", anchored at {}", r.literal(anchor));
        }
        parts.push(text);
    }
    if let Some(values) = &f.included_values {
        parts.push(format!("values {values}"));
    }
    if let Some(null) = f.include_null {
        parts.push(if null { "nulls kept" } else { "nulls left out" }.into());
    }
    if parts.is_empty() {
        "(everything)".into()
    } else {
        parts.join("; ")
    }
}

fn group(fields: &Fields<'_>, ds: Option<&str>, g: &GroupFilter, r: &mut Redact) -> String {
    let level = |name: &Option<String>| {
        name.as_deref().map_or_else(
            || "the field".to_owned(),
            |n| format!("`{}`", fields.label(ds, &FieldRef::new(None, n))),
        )
    };
    let children = |r: &mut Redact| -> Vec<String> {
        g.children.iter().map(|c| group(fields, ds, c, r)).collect()
    };
    match &g.function {
        GroupFilterFunction::Member => format!(
            "{} = {}",
            level(&g.level),
            g.member.as_deref().map_or("?".into(), |m| r.literal(m))
        ),
        GroupFilterFunction::LevelMembers if g.user.contains_key("ui-action-filter") => format!(
            "the members of {} an action selects ({} until one is selected)",
            level(&g.level),
            match g.user.get("ui-enumeration").map(String::as_str) {
                Some("all") => "all",
                _ => "none",
            }
        ),
        GroupFilterFunction::LevelMembers => format!("all members of {}", level(&g.level)),
        GroupFilterFunction::EmptyLevel => format!("no member of {}", level(&g.level)),
        GroupFilterFunction::Range => format!(
            "{} from {} to {}",
            level(&g.level),
            g.from.as_deref().map_or("any".into(), |v| r.literal(v)),
            g.to.as_deref().map_or("any".into(), |v| r.literal(v))
        ),
        GroupFilterFunction::End => format!(
            "the {} {} of {}",
            g.end.as_deref().unwrap_or("top"),
            g.count.as_deref().unwrap_or("?"),
            children(r).join(", ")
        ),
        GroupFilterFunction::Order => format!(
            "{}, ordered {} by {}",
            children(r).join(", "),
            g.direction.as_deref().unwrap_or("ASC"),
            g.expression
                .as_deref()
                .map_or_else(String::new, |e| order_by(fields, ds, e, r))
        ),
        GroupFilterFunction::Filter => format!(
            "{} where `{}`",
            children(r).join(", "),
            r.formula(g.expression.as_deref().unwrap_or(""))
        ),
        GroupFilterFunction::Union
        | GroupFilterFunction::Intersection
        | GroupFilterFunction::Except
        | GroupFilterFunction::Crossjoin
        | GroupFilterFunction::Unknown(_) => {
            format!("{} of ({})", g.function.as_xml(), children(r).join("; "))
        }
    }
}

/// A top N's order: the field with its caption, else the expression.
fn order_by(fields: &Fields<'_>, ds: Option<&str>, expression: &str, r: &mut Redact) -> String {
    match FieldRef::parse(expression) {
        Some(f) => {
            let label = fields.label(ds, &f);
            if label == unbracket(&f.name) {
                format!("`{expression}`")
            } else {
                format!("`{expression}` (\"{label}\")")
            }
        }
        None => format!("`{}`", r.formula(expression)),
    }
}

/// The parameters the worksheet reads, directly or through a formula, at their current values.
fn parameters(out: &mut String, fields: &Fields<'_>, sheet: &Worksheet, r: &mut Redact) {
    let mut names: BTreeSet<String> = BTreeSet::new();
    for d in &sheet.dependencies {
        if d.datasource == PARAMETERS_DATASOURCE {
            names.extend(d.columns.iter().map(|c| c.name.clone()));
        }
        names.extend(
            d.columns
                .iter()
                .filter_map(|c| c.formula())
                .flat_map(references)
                .filter(FieldRef::is_parameter)
                .map(|f| f.name),
        );
    }
    let list: Vec<&Parameter> = fields
        .workbook
        .parameters
        .iter()
        .filter(|p| names.contains(&p.name))
        .collect();
    if list.is_empty() {
        return;
    }
    out.push_str(
        "\nThe parameters it reads, at the value the workbook was saved with (the query uses \
         that value):\n\n| Parameter | Caption | Type | Current value | Domain |\n\
         |---|---|---|---|---|\n",
    );
    for p in list {
        let domain = match (&p.domain_type, &p.range) {
            (_, Some(range)) => format!(
                "range {} to {}{}",
                range.min.as_deref().map_or("any".into(), |v| r.literal(v)),
                range.max.as_deref().map_or("any".into(), |v| r.literal(v)),
                range
                    .granularity
                    .as_deref()
                    .map_or_else(String::new, |g| format!(", step {g}"))
            ),
            (Some(t), None) if !p.members.is_empty() => {
                format!("{} of {} values", t.as_xml(), p.members.len())
            }
            (Some(t), None) => t.as_xml().to_owned(),
            (None, None) => "any".into(),
        };
        let _ = writeln!(
            out,
            "| `{}` | {} | {} | {} | {} |",
            cell(&p.name),
            cell(p.caption.as_deref().unwrap_or("")),
            p.datatype.as_ref().map_or("", |t| t.as_xml()),
            cell(&p.value.as_deref().map_or("(none)".into(), |v| r.literal(v))),
            cell(&domain)
        );
    }
}

fn sorts(
    out: &mut String,
    fields: &Fields<'_>,
    sheet: &Worksheet,
    home: Option<&str>,
    r: &mut Redact,
) {
    if sheet.sorts.is_empty() {
        return;
    }
    out.push_str("\nThe sorts:\n\n");
    // Tableau sorts ascending where the workbook writes no direction.
    let direction = |d: &Option<SortDirection>| match d {
        None | Some(SortDirection::Ascending) => "ascending".to_owned(),
        Some(SortDirection::Descending) => "descending".to_owned(),
        Some(other) => other.as_xml().to_owned(),
    };
    for s in &sheet.sorts {
        let text = match &s.kind {
            SortKind::Computed {
                field,
                direction: d,
                using,
            } => format!(
                "`{}` {}{}",
                fields.label(home, field),
                direction(d),
                using
                    .as_ref()
                    .map_or_else(String::new, |u| format!(" by `{}`", fields.label(home, u)))
            ),
            SortKind::Manual {
                field,
                direction: d,
                members,
            } => {
                let members: Vec<String> = members.iter().map(|m| r.literal(m)).collect();
                format!(
                    "`{}` by hand, {}: {}",
                    fields.label(home, field),
                    direction(d),
                    members.join(", ")
                )
            }
            SortKind::Alphabetic {
                field,
                direction: d,
            } => format!(
                "`{}` alphabetically, {}",
                fields.label(home, field),
                direction(d)
            ),
            SortKind::Natural {
                field,
                direction: d,
            } => format!(
                "`{}` in data source order, {}",
                fields.label(home, field),
                direction(d)
            ),
            SortKind::Shelf {
                field,
                direction: d,
                using,
                shelf,
                ..
            } => format!(
                "`{}` on {}, {}{}",
                fields.label(home, field),
                shelf.as_deref().unwrap_or("its shelf"),
                direction(d),
                using
                    .as_ref()
                    .map_or_else(String::new, |u| format!(" by `{}`", fields.label(home, u)))
            ),
        };
        let _ = writeln!(out, "- {text}");
    }
}

/// The fields a formula refers to (`[Sales]`, `[Parameters].[Rate]`), outside its strings and
/// comments.
pub(crate) fn references(formula: &str) -> Vec<FieldRef> {
    let mut out = Vec::new();
    let mut chars = formula.chars().peekable();
    let bracketed = |chars: &mut std::iter::Peekable<std::str::Chars<'_>>| {
        let mut name = String::from("[");
        while let Some(c) = chars.next() {
            name.push(c);
            if c == ']' {
                if chars.peek() == Some(&']') {
                    name.push(']');
                    chars.next();
                } else {
                    break;
                }
            }
        }
        name
    };
    while let Some(c) = chars.next() {
        match c {
            '[' => {
                let first = bracketed(&mut chars);
                let mut probe = chars.clone();
                if probe.next() == Some('.') && probe.peek() == Some(&'[') {
                    chars.next();
                    chars.next();
                    let second = bracketed(&mut chars);
                    out.push(FieldRef::new(Some(&unbracket(&first)), &second));
                } else {
                    out.push(FieldRef::new(None, &first));
                }
            }
            '"' | '\'' => {
                while let Some(d) = chars.next() {
                    if d == c {
                        if chars.peek() == Some(&c) {
                            chars.next();
                        } else {
                            break;
                        }
                    }
                }
            }
            '/' if chars.peek() == Some(&'/') => {
                while chars.peek().is_some_and(|&d| d != '\n') {
                    chars.next();
                }
            }
            _ => {}
        }
    }
    out
}

/// The model's tables for the data source of `query`, marking the columns that carry the
/// worksheet's fields.
pub(crate) fn model(
    out: &mut String,
    design: &[PhysicalDesign],
    query: &QueryModule,
    workbook: Option<(&Workbook, &Worksheet)>,
    dir: &str,
) {
    let Some(datasource) = query
        .fields
        .iter()
        .find_map(|f| f.instance.segments().nth(1).map(|s| s.into_owned()))
    else {
        return;
    };
    let Some(physical) = design.iter().find(|d| d.datasource == datasource) else {
        out.push_str(
            "\n### What the query may read\n\nThe run holds no model design for this data \
             source (`data/design.json`): the data path did not run for it.\n",
        );
        return;
    };
    // The worksheet's fields by their ids in the design (`fld:<ds>/<column>`), with captions.
    let mut wanted: BTreeMap<String, String> = BTreeMap::new();
    for f in &query.fields {
        let segments: Vec<String> = f.instance.segments().map(|s| s.into_owned()).collect();
        if let [_, ds, instance] = segments.as_slice()
            && let Some(column) = base_column(instance)
        {
            wanted
                .entry(field_id(ds, column))
                .or_insert_with(|| f.title.clone());
        }
    }
    if let Some((wb, sheet)) = workbook {
        let fields = Fields::new(wb, sheet);
        for d in &sheet.dependencies {
            for c in &d.columns {
                wanted
                    .entry(field_id(&d.datasource, &unbracket(&c.name)))
                    .or_insert_with(|| fields.caption(&d.datasource, &c.name));
            }
        }
    }
    let _ = writeln!(
        out,
        "\n### What the query may read\n\nThe semantic model's {} for this data source, as the \
         data path wrote {} (TMDL in `{dir}/data/model/definition/tables/`). Refer to a column \
         as `'Table'[Column]`.",
        if physical.tables.len() == 1 {
            "table"
        } else {
            "tables"
        },
        if physical.tables.len() == 1 {
            "it"
        } else {
            "them"
        }
    );
    for table in &physical.tables {
        let _ = writeln!(
            out,
            "\n#### `{}` ({} columns)\n",
            table.name,
            table.columns.len()
        );
        if !table.row_filters.is_empty() {
            let _ = writeln!(
                out,
                "Its rows already pass the data source's {} filter{}.\n",
                table.row_filters.len(),
                if table.row_filters.len() == 1 {
                    ""
                } else {
                    "s"
                }
            );
        }
        let mut carrying: Vec<(String, String)> = Vec::new();
        let mut others: Vec<String> = Vec::new();
        for c in &table.columns {
            let carries: BTreeSet<&str> = c
                .represents
                .iter()
                .filter_map(|id| wanted.get(id.as_str()).map(String::as_str))
                .collect();
            let kind = match &c.definition {
                ColumnDefinition::Copy { .. } => "copied",
                ColumnDefinition::Derived { .. } => "derived",
                ColumnDefinition::Key { .. } => "key",
                ColumnDefinition::ComputedKey { .. } => "key",
                ColumnDefinition::Rank { .. } => "rank",
                ColumnDefinition::Geocode { .. } => "geocode",
                ColumnDefinition::Microseconds { .. } => "microseconds",
            };
            if carries.is_empty() {
                others.push(format!("`{}` ({})", c.name, type_name(c.value_type)));
            } else {
                let names: Vec<String> = carries.iter().map(|n| format!("`{n}`")).collect();
                carrying.push((
                    format!(
                        "| `{}` | {} | {kind} |",
                        cell(&c.name),
                        type_name(c.value_type)
                    ),
                    names.join(", "),
                ));
            }
        }
        if !carrying.is_empty() {
            out.push_str(
                "Columns that carry the worksheet's fields (copied from the extract, or derived \
                 by the data path from a calculated field):\n\n| Column | Type | Kind | Carries |\n\
                 |---|---|---|---|\n",
            );
            for (row, names) in &carrying {
                let _ = writeln!(out, "{row} {} |", cell(names));
            }
        }
        if !others.is_empty() {
            let _ = writeln!(
                out,
                "\n{}: {}.",
                if carrying.is_empty() {
                    "Its columns"
                } else {
                    "Its other columns"
                },
                others.join(", ")
            );
        }
    }
    if !physical.relationships.is_empty() {
        out.push_str("\nRelationships (many side to one side):\n\n");
        for rel in &physical.relationships {
            let _ = writeln!(
                out,
                "- `'{}'[{}]` to `'{}'[{}]`",
                rel.from.table, rel.from.column, rel.to.table, rel.to.column
            );
        }
    }
}

/// A field's id as the model design writes it in `represents`: `fld:<data source>/<column>`.
fn field_id(datasource: &str, column: &str) -> String {
    NodeId::new(FIELD, [datasource, column])
        .map_or_else(|_| String::new(), |id| id.as_str().to_owned())
}

/// The column of an instance's name: `sum:Sales:qk` → `Sales`.
fn base_column(instance: &str) -> Option<&str> {
    let (_, rest) = instance.split_once(':')?;
    let (column, _) = rest.rsplit_once(':')?;
    Some(column)
}

fn type_name(t: ScalarType) -> &'static str {
    match t {
        ScalarType::Boolean => "boolean",
        ScalarType::Integer => "integer",
        ScalarType::Real => "real",
        ScalarType::String => "text",
        ScalarType::Date => "date",
        ScalarType::DateTime => "date-time",
    }
}

/// The query of the same data source the tool planned whose fields are nearest the worksheet's:
/// the most columns in common, then the most fields as Tableau names them, then the same chart
/// shape, then by name; with how many columns they share, of how many of `query`'s.
pub(crate) fn sibling<'a>(
    input: &'a AppInput,
    query: &QueryModule,
    shape: impl Fn(&QueryModule) -> Option<String>,
) -> Option<(&'a QueryModule, usize, usize)> {
    let datasource = |q: &QueryModule| {
        q.fields
            .iter()
            .find_map(|f| f.instance.segments().nth(1).map(|s| s.into_owned()))
    };
    let columns = |q: &QueryModule| -> BTreeSet<String> {
        q.fields
            .iter()
            .filter_map(|f| {
                let segments: Vec<String> = f.instance.segments().map(|s| s.into_owned()).collect();
                segments
                    .last()
                    .and_then(|i| base_column(i).map(str::to_owned))
            })
            .collect()
    };
    let ids = |q: &QueryModule| -> BTreeSet<String> {
        q.fields.iter().map(|f| f.tableau_id.clone()).collect()
    };
    let home = datasource(query)?;
    let mine = columns(query);
    let my_ids = ids(query);
    let my_shape = shape(query);
    input
        .queries
        .iter()
        .filter(|q| q.name != query.name && q.dax.is_some())
        .filter(|q| datasource(q).as_deref() == Some(home.as_str()))
        .map(|q| {
            let shared = columns(q).intersection(&mine).count();
            let same = ids(q).intersection(&my_ids).count();
            let shaped = usize::from(my_shape.is_some() && shape(q) == my_shape);
            (q, shared, same, shaped)
        })
        .max_by(|a, b| {
            (a.1, a.2, a.3)
                .cmp(&(b.1, b.2, b.3))
                .then_with(|| b.0.name.cmp(&a.0.name))
        })
        .map(|(q, shared, ..)| (q, shared, mine.len()))
}

/// The line that names the sibling query.
pub(crate) fn sibling_line(
    out: &mut String,
    input: &AppInput,
    sibling: Option<(&QueryModule, usize, usize)>,
) {
    let Some((q, shared, mine)) = sibling else {
        out.push_str(
            "\nThe tool planned no other query of this data source: there is none to follow.\n",
        );
        return;
    };
    let sheet = input
        .sheets
        .iter()
        .find(|s| s.id == q.sheet)
        .map_or(q.name.as_str(), |s| s.name.as_str());
    let _ = writeln!(
        out,
        "\nThe tool's query of the same data source nearest in fields: `{QUERIES}{}.dax` \
         (worksheet `{sheet}`; {shared} of this query's {mine} columns in common). Write yours in \
         its form: the same table references, the same way of naming result columns.",
        q.name
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_formulas_references_skip_its_strings_and_comments() {
        let refs = references(
            "IF [Region] = \"[Not a field]\" // [Nor this]\nTHEN [Parameters].[Rate] * [Sales]]x] END",
        );
        let names: Vec<String> = refs.iter().map(FieldRef::to_xml).collect();
        assert_eq!(names, ["[Region]", "[Parameters].[Rate]", "[Sales]]x]"]);
    }

    #[test]
    fn an_instances_column_is_its_middle_part() {
        assert_eq!(base_column("sum:Sales:qk"), Some("Sales"));
        assert_eq!(base_column("none:Order Date:ok"), Some("Order Date"));
        assert_eq!(base_column("Sales"), None);
    }

    #[test]
    fn the_sorts_name_each_kind_its_field_and_its_direction_in_words() {
        use rfm_ir::workbook::worksheet::Sort;

        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../assemble/tests/golden/golden-orders.twb");
        let raw = rfm_tableau::open(&path).expect("golden workbook");
        let workbook = rfm_tableau::extract_with(&raw, &rfm_tableau::ExtractOptions::default())
            .expect("extracted")
            .workbook;
        let mut sheet = workbook
            .worksheets
            .iter()
            .find(|w| w.name == "Sales Mix")
            .expect("a worksheet with dimensions and measures")
            .clone();
        let field = |name: &str| FieldRef::parse(name).expect("a field");
        let sort = |kind: SortKind| Sort {
            id: sheet.id.clone(),
            location: sheet.location.clone(),
            kind,
        };
        sheet.sorts = vec![
            sort(SortKind::Computed {
                field: field("[none:Region:nk]"),
                direction: Some(SortDirection::Descending),
                using: Some(field("[sum:Sales:qk]")),
            }),
            sort(SortKind::Computed {
                field: field("[none:Segment:nk]"),
                direction: None,
                using: None,
            }),
            sort(SortKind::Manual {
                field: field("[none:Segment:nk]"),
                direction: Some(SortDirection::Ascending),
                members: vec![
                    "\"Corporate\"".into(),
                    "\"Consumer\"".into(),
                    "%null%".into(),
                ],
            }),
            sort(SortKind::Alphabetic {
                field: field("[none:Region:nk]"),
                direction: Some(SortDirection::Ascending),
            }),
            sort(SortKind::Alphabetic {
                field: field("[none:Segment:nk]"),
                direction: Some(SortDirection::Descending),
            }),
            sort(SortKind::Shelf {
                field: field("[none:Region:nk]"),
                direction: Some(SortDirection::Descending),
                using: Some(field("[avg:Sales:qk]")),
                shelf: Some("rows".into()),
                innermost: Some(true),
            }),
            sort(SortKind::Shelf {
                field: field("[none:Segment:nk]"),
                direction: None,
                using: None,
                shelf: None,
                innermost: None,
            }),
        ];
        let section = |redact: bool| {
            let mut out = String::new();
            worksheet(&mut out, &workbook, &sheet, &mut Redact::new(redact, None));
            let at = out.find("\nThe sorts:\n\n").expect("a sorts section");
            out[at..].to_owned()
        };
        let lines = |members: [&str; 2]| {
            format!(
                "\nThe sorts:\n\n\
                 - `Region` descending by `SUM(Sales)`\n\
                 - `Segment` ascending\n\
                 - `Segment` by hand, ascending: \"{}\", \"{}\", %null%\n\
                 - `Region` alphabetically, ascending\n\
                 - `Segment` alphabetically, descending\n\
                 - `Region` on rows, descending by `AVG(Sales)`\n\
                 - `Segment` on its shelf, ascending\n",
                members[0], members[1]
            )
        };
        assert_eq!(section(false), lines(["Corporate", "Consumer"]));
        assert_eq!(section(true), lines(["‹m1›", "‹m2›"]));
    }
}
