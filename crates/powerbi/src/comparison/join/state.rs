use std::collections::BTreeSet;

use serde_json::{Value, json};

use crate::{
    inventory::{
        Content, Field, FieldKind, FieldScope, Filter as SavedFilter, Inventory, ModelCatalog,
        ModelColumn, ModelTable, Page, Predicate, Scalar,
    },
    produce::{BindingRefusal, BindingView, VisualBinding},
};

use super::{Settings, unique};
use crate::comparison::{
    Basis, Direction, Filter, NativeType, Part, Projection, SortKey, State, VisualSort,
    capture::native_cell, projection_id,
};

#[cfg(test)]
thread_local! {
    pub(super) static WORK: std::cell::Cell<(usize, usize)> = const { std::cell::Cell::new((0, 0)) };
}

fn part<T>(value: T) -> Part<T> {
    Part {
        basis: Basis::FromDefinition,
        value,
    }
}

pub(super) struct ExpectedState {
    pub(super) state: State,
    pub(super) key: String,
}

pub(super) fn expected(
    inv: &Inventory,
    page: &Page,
    bindings: &BindingView,
    settings: Settings<'_>,
) -> Option<ExpectedState> {
    let id = page.name.as_deref()?;
    let model = inv.model.as_ref()?;
    if !inv.report_status.read
        || !page.status.read
        || page.binding.is_some()
        || inv.report.filter_blocker.is_some()
        || page.filter_blocker.is_some()
        || !inv.bookmarks.is_empty()
        || settings.report_id.is_empty()
        || settings.security_context.is_empty()
        || settings
            .locale
            .split('-')
            .any(|tag| tag.is_empty() || !tag.bytes().all(|c| c.is_ascii_alphanumeric()))
        || settings.viewport.iter().any(|n| !(1..=16_384).contains(n))
        || inv
            .report
            .locale
            .as_deref()
            .is_some_and(|locale| locale != settings.locale)
        || inv
            .pages
            .iter()
            .flat_map(|p| p.visuals.iter())
            .any(|v| v.sync.is_some() || v.advanced_slicer.is_some())
    {
        return None;
    }

    let mut filters = vec![];
    let mut sort = vec![];
    for (scope, owner, saved) in [
        ("report", settings.report_id, &inv.report.filters),
        ("page", id, &page.filters),
    ] {
        for filter in saved.iter() {
            push_filter(model, filter, scope, owner, &mut filters)?;
        }
    }
    for visual in page.visuals.iter() {
        if visual.filter_blocker.is_some()
            || visual.selection.is_some()
            || (visual.visual_type.as_deref() == Some("slicer")
                && !(visual.status.read
                    && visual.slicer_objects_read
                    && visual.facts.plain_slicer_data
                    && visual.filters.iter().all(|f| f.predicate.is_none())
                    && matches!(&visual.content, Some(Content::Slicer(_)))))
        {
            return None;
        }
        for filter in visual.filters.iter() {
            push_filter(
                model,
                filter,
                "visual",
                visual.name.as_deref()?,
                &mut filters,
            )?;
        }
        let Some(query) = &visual.query else { continue };
        let multi_level_bar = matches!(
            visual.visual_type.as_deref(),
            Some("barChart" | "clusteredBarChart")
        ) && query
            .roles
            .iter()
            .any(|r| r.name.as_str() == "Category" && r.projections.len() > 1);
        let closed = if multi_level_bar
            && visual.status.read
            && let [category, value] = &*query.roles
            && let [first, second] = &*category.projections
            && let [measure] = &*value.projections
        {
            category.name.as_str() == "Category"
                && value.name.as_str() == "Y"
                && first.active == Some(true)
                && second.active == Some(false)
                && measure.active != Some(false)
                && [first, second]
                    .iter()
                    .all(|p| p.field.kind == FieldKind::Column && p.field.aggregate.is_none())
                && (measure.field.kind == FieldKind::Measure || measure.field.aggregate.is_some())
        } else {
            false
        };
        if query
            .roles
            .iter()
            .flat_map(|role| role.projections.iter())
            .any(|p| {
                p.field.kind == FieldKind::Hierarchy
                    || (p.active == Some(false) && !closed)
                    || p.field.level.is_some()
            })
            || (multi_level_bar && !closed)
        {
            return None;
        }
        if query.default_sort == Some(true) {
            // A visual with no produced query has no verdict, so its default order cannot matter.
            match bindings.lookup(id, visual.name.as_deref()?) {
                Err(BindingRefusal::Unbound) => continue,
                Ok(b) if b.columns.iter().filter(|c| c.role == "group").count() == 1 => continue,
                _ => return None,
            }
        }
        if !query.sort.is_empty() {
            let keys = query
                .sort
                .iter()
                .map(|key| {
                    let direction = match key.direction.as_str() {
                        "Ascending" => Direction::Asc,
                        "Descending" => Direction::Desc,
                        _ => return None,
                    };
                    Some(SortKey {
                        column_id: field_id(&key.field)?,
                        direction,
                    })
                })
                .collect::<Option<_>>()?;
            sort.push(VisualSort {
                visual_id: visual.name.as_deref()?.into(),
                keys,
            });
        }
    }
    let state = State {
        mode: part("savedOpen".into()),
        filters: part(filters),
        slicers: part(vec![]),
        viewport: part(settings.viewport),
        locale: part(settings.locale.into()),
        sort: part(sort),
        drill: part(vec![]),
        security_context: part(settings.security_context.into()),
    };
    #[cfg(test)]
    WORK.with(|work| {
        let (keys, filters) = work.get();
        work.set((keys + 1, filters));
    });
    let key = state.key().ok()?;
    Some(ExpectedState { state, key })
}

fn field_id(field: &Field) -> Option<String> {
    let binding = field
        .binding
        .as_ref()
        .filter(|b| b.scope == FieldScope::Model)?;
    let projection = match (field.kind, field.aggregate) {
        (FieldKind::Column, None) => Projection::Group,
        (FieldKind::Measure, None) => Projection::Measure,
        (FieldKind::Column, Some(code)) => Projection::Aggregate(match code {
            0 => "SUM",
            1 => "AVERAGE",
            2 => "DISTINCTCOUNT",
            3 => "MIN",
            4 => "MAX",
            5 => "COUNTA",
            _ => return None,
        }),
        _ => return None,
    };
    Some(projection_id(&binding.entity, &binding.name, projection))
}

fn table<'a>(model: &'a ModelCatalog, name: &str) -> Option<&'a ModelTable> {
    unique(
        model
            .tables
            .iter()
            .filter(|t| t.name.as_deref() == Some(name)),
    )
    .ok()
    .filter(|t| t.status.read)
}

fn column<'a>(model: &'a ModelCatalog, name: &str, field: &str) -> Option<&'a ModelColumn> {
    unique(
        table(model, name)?
            .columns
            .iter()
            .filter(|c| c.name.as_str() == field),
    )
    .ok()
    .filter(|c| c.status.read)
}

fn push_filter(
    model: &ModelCatalog,
    saved: &SavedFilter,
    scope: &str,
    owner: &str,
    out: &mut Vec<Filter>,
) -> Option<()> {
    if saved.refused_by.is_some() {
        return None;
    }
    let Some(predicate) = &saved.predicate else {
        return Some(());
    };
    let mut rest = vec![predicate];
    while let Some(next) = rest.pop() {
        match next {
            Predicate::And { left, right } => rest.extend([&**right, &**left]),
            Predicate::In { field, values }
                if field.kind == FieldKind::Column && field.aggregate.is_none() =>
            {
                let bound = field.binding.as_ref()?;
                let column = column(model, &bound.entity, &bound.name)?;
                let ty = match column.data_type.as_deref()? {
                    "string" => NativeType::Text,
                    "boolean" => NativeType::Bool,
                    "int64" => NativeType::I64,
                    "double" => NativeType::F64,
                    "decimal" => NativeType::Decimal4,
                    "dateTime" => NativeType::DateTime,
                    _ => return None,
                };
                let values = values
                    .iter()
                    .map(|v| literal(v, ty))
                    .collect::<Option<Vec<_>>>()?;
                if values.is_empty() {
                    return None;
                }
                out.push(Filter {
                    scope: scope.into(),
                    owner_id: owner.into(),
                    field_id: field_id(field)?,
                    ty: serde_json::to_value(ty).ok()?.as_str()?.into(),
                    op: "in".into(),
                    values,
                });
            }
            _ => return None,
        }
    }
    Some(())
}

fn literal(value: &Scalar, ty: NativeType) -> Option<Value> {
    let wire = match (ty, value) {
        (_, Scalar::Null) => Value::Null,
        (NativeType::Text, Scalar::Text(s)) => json!(s.as_str()),
        (NativeType::Bool, Scalar::Boolean(v)) => json!(v),
        (NativeType::I64, Scalar::Integer(v)) => json!(v.to_string()),
        (NativeType::F64, Scalar::Integer(n)) if n.unsigned_abs() <= 1_u64 << 53 => {
            json!(n.to_string())
        }
        (NativeType::F64, Scalar::Decimal(s)) => {
            let n = s.parse::<f64>().ok()?;
            json!(if n == 0.0 { "0".into() } else { n.to_string() })
        }
        (NativeType::Decimal4, Scalar::Integer(n)) => json!(n.checked_mul(10_000)?.to_string()),
        (NativeType::Decimal4, Scalar::Decimal(s)) => {
            let (whole, fraction) = s.split_once('.').unwrap_or((s.as_str(), ""));
            let scale = u8::try_from(fraction.len()).ok()?;
            let units =
                super::super::decimal4_units(format!("{whole}{fraction}").parse().ok()?, scale)?;
            json!(units.to_string())
        }
        (NativeType::DateTime, Scalar::DateTime(s)) => {
            let time = s.replace(' ', "T");
            json!(time.strip_suffix(".000").unwrap_or(&time))
        }
        _ => return None,
    };
    native_cell(ty, &wire)?;
    Some(wire)
}

pub(super) struct PageClock<'a> {
    model: &'a ModelCatalog,
    unsafe_visuals: BTreeSet<&'a str>,
}

impl<'a> PageClock<'a> {
    pub(super) fn new(inv: &'a Inventory, state: &'a State) -> Option<Self> {
        let model = inv.model.as_ref()?;
        let opaque_context = model.context.iter().any(|c| !c.status.read || !c.qna_only);
        if !model.status.read
            || opaque_context
            || inv.excluded_parts.iter().any(|p| p.refused_by.is_some())
            || !inv.extensions.is_empty()
            || model
                .tables
                .iter()
                .any(|t| t.calculation_group || !t.status.read || !import_only(model, t))
        {
            return None;
        }
        let unsafe_visuals = filter_clock(state, |f| {
            serde_json::from_str::<(String, String, String, Option<String>)>(&f.field_id).is_ok_and(
                |(kind, table, column, agg)| {
                    kind == "group" && agg.is_none() && physical(model, &table, &column)
                },
            )
        })?;
        Some(Self {
            model,
            unsafe_visuals,
        })
    }

    pub(super) fn allows(&self, binding: &VisualBinding) -> bool {
        !self.unsafe_visuals.contains(binding.visual.as_str())
            && binding.columns.iter().all(|field| {
                if field.role == "measure" {
                    safe_measure(self.model, &field.table, &field.field, 64)
                } else {
                    physical(self.model, &field.table, &field.field)
                }
            })
    }
}

fn filter_clock(state: &State, mut safe: impl FnMut(&Filter) -> bool) -> Option<BTreeSet<&str>> {
    let mut unsafe_visuals = BTreeSet::new();
    for filter in &state.filters.value {
        #[cfg(test)]
        WORK.with(|work| {
            let (keys, filters) = work.get();
            work.set((keys, filters + 1));
        });
        if !safe(filter) {
            if filter.scope != "visual" {
                return None;
            }
            unsafe_visuals.insert(filter.owner_id.as_str());
        }
    }
    Some(unsafe_visuals)
}

fn import_only(model: &ModelCatalog, owner: &ModelTable) -> bool {
    let default = model
        .definition
        .as_ref()
        .and_then(|d| d.default_mode.as_deref());
    !owner.partitions.is_empty()
        && owner.partitions.iter().all(|p| {
            p.status.read
                && p.mode
                    .as_deref()
                    .or(default)
                    .is_some_and(|m| m.eq_ignore_ascii_case("import"))
        })
}

fn physical(model: &ModelCatalog, table: &str, field: &str) -> bool {
    column(model, table, field)
        .is_some_and(|c| c.expression.is_none() && c.data_type.is_some() && !c.field_parameter)
}

fn safe_measure(model: &ModelCatalog, entity: &str, field: &str, depth: u8) -> bool {
    if depth == 0 {
        return false;
    }
    let Some(expression) = table(model, entity)
        .and_then(|t| unique(t.measures.iter().filter(|m| m.name.as_str() == field)).ok())
        .filter(|m| m.status.read)
        .and_then(|m| m.expression.as_deref())
        .map(str::trim)
    else {
        return false;
    };

    // Whitelist a stored-column aggregate or an exact measure reference. Unknown DAX
    // expressions and cycles cannot establish clock independence.
    if let Some((function, arg)) = expression.split_once('(')
        && matches!(
            function.trim(),
            "SUM" | "MIN" | "MAX" | "AVERAGE" | "COUNT" | "COUNTA" | "DISTINCTCOUNT"
        )
        && let Some(arg) = arg.strip_suffix(')').map(str::trim)
    {
        return model
            .tables
            .iter()
            .filter_map(|t| Some((t.name.as_deref()?, t)))
            .any(|(name, table)| {
                table.columns.iter().any(|col| {
                    qualified(arg, name, col.name.as_str()) && physical(model, name, &col.name)
                })
            });
    }
    let mut targets = model
        .tables
        .iter()
        .filter_map(|t| Some((t.name.as_deref()?, t)))
        .flat_map(|(name, t)| t.measures.iter().map(move |m| (name, m.name.as_str())))
        .filter(|&(name, field)| {
            qualified(expression, name, field) || bracketed(expression, field)
        });
    let (Some((name, field)), None) = (targets.next(), targets.next()) else {
        return false;
    };
    safe_measure(model, name, field, depth - 1)
}

fn qualified(expression: &str, table: &str, field: &str) -> bool {
    if let Some(quoted) = expression.strip_prefix('\'') {
        return strip_escaped(quoted, table, '\'')
            .and_then(|tail| tail.strip_prefix('\''))
            .is_some_and(|tail| bracketed(tail, field));
    }
    !table.is_empty()
        && table
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'_')
        && expression
            .strip_prefix(table)
            .is_some_and(|tail| bracketed(tail, field))
}

fn bracketed(expression: &str, field: &str) -> bool {
    expression
        .strip_prefix('[')
        .and_then(|field_ref| strip_escaped(field_ref, field, ']'))
        == Some("]")
}

fn strip_escaped<'a>(mut text: &'a str, name: &str, escape: char) -> Option<&'a str> {
    for part in name.split_inclusive(escape) {
        text = text.strip_prefix(part)?;
        if part.ends_with(escape) {
            text = text.strip_prefix(escape)?;
        }
    }
    Some(text)
}
