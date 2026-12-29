//! Validate the ready inventory against the producer's smaller, closed vocabulary.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use crate::budget::Budget;
use crate::error::Reason;
use crate::facts::ElementFormat;
use crate::inventory::{
    self as src, FieldKind, FieldScope, Inventory, ModelColumn, ModelMeasure, ModelTable, Page,
    Projection, Role, Visual,
};
use crate::{Error, Limit};

use super::dax::{Qualified, TableName};
use super::filters::{self, Filter};
use super::number_format::{Pattern, adorns_only, classify, date_only};
use super::{Omission, Refusal, RefusalKind as R, Shape, owned};

#[derive(Clone, Copy, Debug)]
pub(super) struct Field<'a> {
    pub(super) table: &'a str,
    pub(super) name: &'a str,
    pub(super) data_type: Option<&'a str>,
}

impl PartialEq for Field<'_> {
    fn eq(&self, other: &Self) -> bool {
        (self.table, self.name) == (other.table, other.name)
    }
}

impl Eq for Field<'_> {}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum Aggregate {
    Sum,
    Average,
    Min,
    Max,
    Count,
    CountDistinct,
}

impl Aggregate {
    fn from_code(code: u64) -> Option<Self> {
        Some(match code {
            0 => Self::Sum,
            1 => Self::Average,
            2 => Self::CountDistinct,
            3 => Self::Min,
            4 => Self::Max,
            5 => Self::Count,
            _ => return None,
        })
    }

    pub(super) const fn dax(self) -> &'static str {
        match self {
            Self::Sum => "SUM",
            Self::Average => "AVERAGE",
            Self::Min => "MIN",
            Self::Max => "MAX",
            Self::Count => "COUNTA",
            Self::CountDistinct => "DISTINCTCOUNT",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Value<'a> {
    pub(super) field: Field<'a>,
    pub(super) aggregate: Option<Aggregate>,
    pub(super) label: &'a str,
    pub(super) format: Option<&'a str>,
}

#[derive(Clone, Copy)]
pub(super) struct Group<'a> {
    pub(super) field: Field<'a>,
    pub(super) sort_by: Option<Field<'a>>,
    pub(super) role: &'a str,
    pub(super) label: &'a str,
    pub(super) format: Option<&'a str>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum By<'a> {
    Column(Field<'a>),
    Value,
}

#[derive(Clone, Copy)]
pub(super) struct Order<'a> {
    pub(super) by: By<'a>,
    pub(super) descending: bool,
    pub(super) saved: bool,
}

pub(super) struct Ready<'a> {
    pub(super) groups: Vec<Group<'a>>,
    pub(super) value: Value<'a>,
    pub(super) filters: Vec<Filter<'a>>,
    pub(super) order: Vec<Order<'a>>,
    pub(super) omissions: Vec<Omission>,
}

pub(super) struct Context<'a> {
    pub(super) b: &'a Budget,
    pub(super) inv: &'a Inventory,
    tables: BTreeMap<&'a str, &'a ModelTable>,
    columns: BTreeMap<(&'a str, &'a str), &'a ModelColumn>,
    measures: BTreeMap<(&'a str, &'a str), &'a ModelMeasure>,
    pub(super) slicers: BTreeMap<&'a str, Vec<&'a Visual>>,
    pub(super) prefix: String,
}

impl<'a> Context<'a> {
    pub(super) fn new(inv: &'a Inventory, b: &'a Budget) -> Result<Self, Limit> {
        let mut out = Self {
            b,
            inv,
            tables: BTreeMap::new(),
            columns: BTreeMap::new(),
            measures: BTreeMap::new(),
            slicers: BTreeMap::new(),
            prefix: String::new(),
        };
        let mut reserved_prefixes = BTreeSet::new();
        let mut reserve_prefix = |name: &str| -> Result<(), Limit> {
            b.reserve(128)?;
            if let Some(head) = name.get(..5)
                && head.eq_ignore_ascii_case("__rfm")
                && let Some(n) = name[5..]
                    .split(['Z', 'z'])
                    .next()
                    .and_then(|n| n.parse::<u32>().ok())
            {
                reserved_prefixes.insert(n);
            }
            Ok(())
        };
        if let Some(model) = &inv.model {
            for table in b.visits(model.tables.iter()) {
                let table = table?;
                let Some(name) = table.name.as_deref().filter(|_| table.status.read) else {
                    continue;
                };
                reserve_prefix(name)?;
                out.tables.insert(name, table);
                for column in b.visits(table.columns.iter()) {
                    let column = column?;
                    reserve_prefix(&column.name)?;
                    if column.status.read {
                        out.columns.insert((name, &column.name), column);
                    }
                }
                for measure in b.visits(table.measures.iter()) {
                    let measure = measure?;
                    reserve_prefix(&measure.name)?;
                    if measure.status.read {
                        out.measures.insert((name, &measure.name), measure);
                    }
                }
            }
        }
        let nonce = (0..)
            .find(|n| !reserved_prefixes.contains(n))
            .unwrap_or_default();
        out.prefix = format!("__rfm{nonce}Z");
        for page in b.visits(inv.pages.iter()) {
            for visual in b.visits(page?.visuals.iter()) {
                let visual = visual?;
                if let Some(group) = &visual.sync
                    && visual
                        .selection
                        .as_ref()
                        .is_some_and(|s| s.predicate.is_some())
                {
                    b.reserve(128)?;
                    out.slicers
                        .entry(group.name.as_str())
                        .or_default()
                        .push(visual);
                }
            }
        }
        Ok(out)
    }

    pub(super) fn resolve(&self, input: &'a src::Field) -> Option<Field<'a>> {
        let binding = input.binding.as_ref()?;
        if binding.scope != FieldScope::Model {
            return None;
        }
        let table = binding.entity.as_str();
        let name = binding.name.as_str();
        let data_type = match input.kind {
            FieldKind::Column => self.columns.get(&(table, name))?.data_type.as_deref(),
            FieldKind::Measure => self.measures.get(&(table, name))?.data_type.as_deref(),
            FieldKind::Hierarchy => return None,
        };
        Some(Field {
            table,
            name,
            data_type,
        })
    }

    pub(super) fn model_refusal(&self, field: &src::Field) -> Option<Refusal> {
        let bound = field.binding.as_ref()?;
        let table = bound.entity.as_str();
        let name = bound.name.as_str();
        let qualified = Qualified(Field {
            table,
            name,
            data_type: None,
        });
        if self.tables.get(table).is_some_and(|t| t.calculation_group) {
            Some(R::CalculationGroup.dax_name(TableName(table)))
        } else if field.kind == FieldKind::Column
            && self
                .columns
                .get(&(table, name))
                .is_some_and(|c| c.field_parameter)
        {
            Some(R::FieldParameter.dax_name(qualified))
        } else if bound.scope == FieldScope::Report {
            Some(R::ReportMeasure.dax_name(qualified))
        } else {
            None
        }
    }

    fn sort_by(&self, field: Field<'a>) -> Result<Option<Field<'a>>, Refusal> {
        let Some(name) = self
            .columns
            .get(&(field.table, field.name))
            .and_then(|c| c.sort_by_column.as_deref())
        else {
            return Ok(None);
        };
        let mut sort_by = Field {
            table: field.table,
            name,
            data_type: None,
        };
        let Some(col) = self.columns.get(&(field.table, name)) else {
            return Err(R::OrderField.dax_name(Qualified(sort_by)));
        };
        if col.field_parameter {
            return Err(R::FieldParameter.dax_name(Qualified(sort_by)));
        }
        sort_by.data_type = col.data_type.as_deref();
        Ok(Some(sort_by))
    }
}

pub(super) fn numeric(data_type: &str) -> bool {
    ["int64", "double", "decimal"]
        .into_iter()
        .any(|name| data_type.eq_ignore_ascii_case(name))
}

pub(super) fn compile<'a>(
    ctx: &Context<'a>,
    page: &'a Page,
    visual: &'a Visual,
    shape: Shape,
) -> Result<Result<Ready<'a>, Refusal>, Error> {
    let Some(query) = &visual.query else {
        return Ok(Err(R::NoQuery.bare()));
    };
    if let Some(binding) = query.binding.as_ref().filter(|b| !b.ready) {
        return Ok(Err(R::QueryBlocked.code(binding.refused_by.as_ref())));
    }
    if query.roles.iter().all(|role| role.projections.is_empty()) {
        return Ok(Err(R::NoQuery.bare()));
    }
    if query.binding.is_none() {
        return Err(Reason::CoverageInvariant.into());
    }
    let projections = query
        .roles
        .iter()
        .flat_map(|role| role.projections.iter().map(move |p| (role, p)));
    let project_count = projections.clone().count() as u64;
    ctx.b.reserve(project_count * 512)?;
    ctx.b.step(project_count)?;
    let closed = closed_level(ctx, shape, &query.roles);
    for (role, p) in projections.clone() {
        if !closed && p.active.is_some_and(|a| !a || role.projections.len() != 1) {
            return Ok(Err(R::DrillState.detail(&role.name)));
        }
    }
    if let Some((role, _)) = projections
        .clone()
        .find(|(_, p)| p.field.kind == FieldKind::Hierarchy)
    {
        return Ok(Err(R::HierarchyLevel.detail(&role.name)));
    }

    let filters = filters::compile(ctx, page, visual)?;
    let mut unsupported = None;
    for field in projections
        .clone()
        .map(|(_, p)| &p.field)
        .chain(query.sort.iter().map(|s| &s.field))
    {
        super::first(&mut unsupported, ctx.model_refusal(field));
    }
    if let Err(failure) = &filters
        && failure.reason <= R::ReportMeasure
    {
        super::first(&mut unsupported, Some(failure.clone()));
    }
    if let Some(failure) = unsupported {
        return Ok(Err(failure));
    }
    if let Some((role, _)) = projections
        .clone()
        .find(|(role, _)| role.name.as_str() == "SmallMultiples")
    {
        return Ok(Err(R::SmallMultiples.detail(&role.name)));
    }
    if let Some((role, _)) = projections
        .clone()
        .find(|(role, _)| role.name.as_str() == "Y2")
    {
        return Ok(Err(R::SecondaryAxis.detail(&role.name)));
    }
    if let Some(role) = query.roles.iter().find(|role| role.show_all == Some(true)) {
        return Ok(Err(R::ItemsWithNoData.detail(&role.name)));
    }

    let mut groups = vec![];
    let mut value = None;
    let mut value_count = 0;
    let mut bad_role = visual.facts.member.as_deref().map(owned);
    let mut failure = None;
    let mut series = None;
    let shown = projections.filter(|(_, p)| p.active != Some(false));
    for (role, p) in shown.clone() {
        let name = role.name.as_str();
        let Some(field) = ctx.resolve(&p.field) else {
            return Err(Reason::CoverageInvariant.into());
        };
        let grouping = p.field.kind == FieldKind::Column && p.field.aggregate.is_none();
        match (shape, name) {
            (Shape::Card, "Values")
            | (Shape::Treemap, "Group" | "Values")
            | (Shape::Column | Shape::Bar | Shape::Line, "Category" | "Y" | "Series") => {}
            _ => {
                bad_role.get_or_insert_with(|| format!("query.queryState.{name}"));
                continue;
            }
        }
        if p.hidden == Some(true) {
            bad_role.get_or_insert_with(|| format!("query.queryState.{name}.projections.hidden"));
        }
        if matches!(shape, Shape::Bar | Shape::Column) && name == "Series" {
            series.get_or_insert(field);
        }
        if grouping {
            if ctx
                .columns
                .get(&(field.table, field.name))
                .is_some_and(|c| c.keep_unique_rows)
            {
                super::first(
                    &mut failure,
                    Some(R::KeepUniqueRows.dax_name(Qualified(field))),
                );
            }
            let sort_by = match ctx.sort_by(field) {
                Ok(sort_by) => sort_by,
                Err(refused) => {
                    super::first(&mut failure, Some(refused));
                    None
                }
            };
            groups.push(Group {
                field,
                sort_by,
                role: name,
                label: label(p, field),
                format: None,
            });
        } else {
            let aggregate = p.field.aggregate.and_then(Aggregate::from_code);
            if let Some(code) = p.field.aggregate.filter(|_| aggregate.is_none()) {
                super::first(
                    &mut failure,
                    Some(R::Aggregation.detail(&format!("{code}"))),
                );
            }
            if (p.field.kind == FieldKind::Measure && field.data_type.is_some_and(|t| !numeric(t)))
                || (matches!(aggregate, Some(Aggregate::Min | Aggregate::Max))
                    && !field.data_type.is_some_and(numeric))
            {
                super::first(&mut failure, Some(R::ValueType.dax_name(Qualified(field))));
            }
            value_count += 1;
            value.get_or_insert(Value {
                field,
                aggregate,
                label: label(p, field),
                format: None,
            });
        }
    }
    if let Some(series) = series {
        super::first(&mut failure, Some(R::Series.dax_name(Qualified(series))));
    }
    if value_count > 1 {
        super::first(
            &mut failure,
            Some(R::SeveralValues.detail(&value_count.to_string())),
        );
    }
    if value.is_none() {
        super::first(&mut failure, Some(R::NoValue.bare()));
    }
    let order = match ordering(ctx, query, &groups, value) {
        Ok(order) => order,
        Err(refused) => {
            super::first(&mut failure, Some(refused));
            vec![]
        }
    };
    let filters = match filters {
        Ok(filters) => filters,
        Err(refused) => {
            super::first(&mut failure, Some(refused));
            vec![]
        }
    };
    if let Some(failure) = failure {
        return Ok(Err(failure));
    }
    if !shape_roles(shape, &query.roles, &groups) {
        bad_role.get_or_insert_with(|| {
            let group = if shape == Shape::Treemap {
                "Group"
            } else {
                "Category"
            };
            if shape != Shape::Card
                && !query
                    .roles
                    .iter()
                    .any(|role| role.name.as_str() == group && !role.projections.is_empty())
            {
                format!("query.queryState.{group}")
            } else {
                owned("query.queryState")
            }
        });
    }
    if let Some(path) = bad_role {
        return Ok(Err(R::Member.detail(&path)));
    }
    let mut value = value.ok_or(Reason::CoverageInvariant)?;
    let mut omissions = vec![Omission::FilterPane];
    if visual.facts.conditional_formatting {
        omissions.push(Omission::ConditionalFormatting);
    }
    if visual.facts.analytics_line {
        omissions.push(Omission::AnalyticsLine);
    }
    if closed || visual.drill_filter_other_visuals.is_some() || visual.facts.drill_disabled {
        omissions.push(Omission::DrillInteraction);
    }
    if shape == Shape::Line && groups.len() == 2 {
        omissions.push(Omission::Legend);
    }
    if shape == Shape::Treemap {
        omissions.push(Omission::TileLayout);
    }
    if visual.facts.element_format == ElementFormat::Refused {
        return Ok(Err(R::FormatNotApplied.dax_name(Qualified(value.field))));
    }
    ctx.b.step(project_count)?;
    let mut unapplied = (visual.facts.element_format != ElementFormat::None)
        .then_some(Omission::UnappliedNumberFormat);
    let mut grouped = groups.iter_mut();
    for (_, projection) in shown {
        let (field, slot) =
            if projection.field.kind == FieldKind::Column && projection.field.aggregate.is_none() {
                let group = grouped.next().ok_or(Reason::CoverageInvariant)?;
                (group.field, &mut group.format)
            } else {
                (value.field, &mut value.format)
            };
        match field_format(ctx, projection, field)? {
            FieldFormat::None => {}
            FieldFormat::Applied(_, Pattern::Scaled)
                if visual.facts.element_format == ElementFormat::GeneralNamed =>
            {
                return Ok(Err(R::FormatNotApplied.dax_name(Qualified(field))));
            }
            FieldFormat::Applied(pattern, _) => *slot = Some(pattern),
            FieldFormat::Named
                if projection.field.kind == FieldKind::Measure
                    || (field.data_type.is_some_and(numeric)
                        && !matches!(projection.field.aggregate, Some(2 | 5))) =>
            {
                unapplied = Some(Omission::UnappliedNumberFormat);
            }
            FieldFormat::Named => {
                unapplied.get_or_insert(Omission::NumberFormat);
            }
            FieldFormat::Refused => {
                return Ok(Err(R::FormatNotApplied.dax_name(Qualified(field))));
            }
        }
    }
    if let Some(omission) = unapplied {
        omissions.push(omission);
    }
    if visual.facts.logarithmic_axis {
        omissions.push(Omission::LogarithmicAxis);
    }
    if shape == Shape::Card
        && (visual.facts.label_precision
            || !visual
                .facts
                .units_none
                .unwrap_or(ctx.inv.report.default_display_units_to_none == Some(true)))
    {
        omissions.push(Omission::DisplayUnits);
    }
    Ok(Ok(Ready {
        groups,
        value,
        filters,
        order,
        omissions,
    }))
}

enum FieldFormat<'a> {
    None,
    Applied(&'a str, Pattern),
    Named,
    Refused,
}

fn field_format<'a>(
    ctx: &Context<'a>,
    projection: &'a Projection,
    field: Field<'a>,
) -> Result<FieldFormat<'a>, Error> {
    use FieldFormat::{Applied, Named, None as Ignored, Refused};

    let own = projection.format.as_deref().filter(|p| !p.is_empty());
    let key = (field.table, field.name);
    let is_measure = projection.field.kind == FieldKind::Measure;
    let model = if is_measure {
        let measure = ctx.measures.get(&key).ok_or(Reason::CoverageInvariant)?;
        if measure.has_dynamic_format {
            return Ok(Refused);
        }
        measure.format_string.as_deref()
    } else {
        let column = ctx.columns.get(&key).ok_or(Reason::CoverageInvariant)?;
        column.format_string.as_deref()
    };
    let Some(pattern) = own.or(model.filter(|p| !p.is_empty())) else {
        return Ok(Ignored);
    };
    let count = matches!(projection.field.aggregate, Some(2 | 5));
    let date = field
        .data_type
        .is_some_and(|t| t.eq_ignore_ascii_case("dateTime"));
    let text_or_boolean = field
        .data_type
        .is_some_and(|t| t.eq_ignore_ascii_case("string") || t.eq_ignore_ascii_case("boolean"));

    if !is_measure && own.is_none() && (text_or_boolean || (date && count)) {
        return Ok(Ignored);
    }
    ctx.b.step(pattern.len() as u64)?;
    if !is_measure && date && !count {
        return Ok(
            if own.is_none() || date_only(pattern) || adorns_only(pattern) {
                Named
            } else {
                Refused
            },
        );
    }
    let apply = is_measure
        || if count {
            own.is_some() && field.data_type.is_some()
        } else {
            field.data_type.is_some_and(numeric)
        };
    Ok(match classify(pattern) {
        Some(kind) if apply => Applied(pattern, kind),
        Some(Pattern::Unscaled) => Named,
        None if adorns_only(pattern) => Named,
        _ => Refused,
    })
}

/// Whether a bar shows its first category level and saves the second as not shown.
fn closed_level<'a>(ctx: &Context<'a>, shape: Shape, roles: &'a [Role]) -> bool {
    let (Shape::Bar, [category, value]) = (shape, roles) else {
        return false;
    };
    let ([first, second], [measure]) = (&*category.projections, &*value.projections) else {
        return false;
    };
    category.name.as_str() == "Category"
        && value.name.as_str() == "Y"
        && first.active == Some(true)
        && second.active == Some(false)
        && second.hidden != Some(true)
        && measure.active != Some(false)
        && ctx.resolve(&first.field) != ctx.resolve(&second.field)
        && [first, second]
            .iter()
            .all(|p| p.field.kind == FieldKind::Column && p.field.aggregate.is_none())
}

fn shape_roles(shape: Shape, roles: &[Role], groups: &[Group<'_>]) -> bool {
    let role_count = |name| {
        roles
            .iter()
            .filter(|role| role.name.as_str() == name)
            .flat_map(|role| role.projections.iter())
            .filter(|p| p.active != Some(false))
            .count()
    };
    match shape {
        Shape::Card => groups.is_empty() && role_count("Values") == 1,
        Shape::Treemap => {
            groups.len() == 1
                && groups[0].role == "Group"
                && role_count("Group") == 1
                && role_count("Values") == 1
        }
        Shape::Bar | Shape::Column => {
            groups.len() == 1
                && groups[0].role == "Category"
                && role_count("Category") == 1
                && role_count("Y") == 1
        }
        Shape::Line => {
            matches!(
                groups,
                [Group {
                    role: "Category",
                    ..
                }] | [
                    Group {
                        role: "Category",
                        ..
                    },
                    Group { role: "Series", .. }
                ]
            ) && role_count("Category") == 1
                && role_count("Series") == usize::from(groups.len() == 2)
                && role_count("Y") == 1
        }
    }
}

fn label<'a>(p: &'a Projection, field: Field<'a>) -> &'a str {
    p.display_name
        .as_deref()
        .or(p.native_query_ref.as_deref())
        .unwrap_or(field.name)
}

fn ordering<'a>(
    ctx: &Context<'a>,
    query: &'a src::Query,
    groups: &[Group<'a>],
    value: Option<Value<'a>>,
) -> Result<Vec<Order<'a>>, Refusal> {
    let mut order = vec![];
    for sort in query.sort.iter() {
        let field = ctx.resolve(&sort.field).ok_or_else(|| {
            R::OrderField.dax_name(Qualified(Field {
                table: &sort.field.entity,
                name: &sort.field.name,
                data_type: None,
            }))
        })?;
        let descending = sort.direction.as_str() == "Descending";
        if let Some(group) = groups.iter().find(|g| g.field == field)
            && sort.field.kind == FieldKind::Column
            && sort.field.aggregate.is_none()
        {
            add_group(&mut order, group, descending, true);
        } else if value.is_some_and(|v| {
            v.field == field
                && match sort.field.kind {
                    FieldKind::Measure => v.aggregate.is_none(),
                    FieldKind::Column => sort
                        .field
                        .aggregate
                        .is_some_and(|a| Aggregate::from_code(a) == v.aggregate),
                    FieldKind::Hierarchy => false,
                }
        }) && !groups.iter().any(|group| group.role == "Series")
        {
            add_order(&mut order, By::Value, descending, true);
        } else {
            return Err(R::OrderField.dax_name(Qualified(field)));
        }
    }
    for group in groups {
        if !order.iter().any(|key| key.by == By::Column(group.field)) {
            add_group(&mut order, group, false, false);
        }
    }
    Ok(order)
}

fn add_group<'a>(orders: &mut Vec<Order<'a>>, group: &Group<'a>, descending: bool, saved: bool) {
    if let Some(field) = group.sort_by {
        add_order(orders, By::Column(field), descending, saved);
    }
    add_order(orders, By::Column(group.field), descending, saved);
}

fn add_order<'a>(orders: &mut Vec<Order<'a>>, by: By<'a>, descending: bool, saved: bool) {
    if !orders.iter().any(|key| key.by == by) {
        orders.push(Order {
            by,
            descending,
            saved,
        });
    }
}
