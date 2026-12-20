//! Member order of the discrete fields of the view.

use rfm_ir::semantic::FieldKind;
use rfm_ir::visual::{Direction, Feature, FieldUse, Layer, MemberOrder, OrderSource, Ordering};
use rfm_ir::workbook::worksheet::{Sort, SortKind};
use rfm_ir::workbook::{FieldRef, SortDirection};
use rfm_ir::{Diagnostic, SupportLevel};

use crate::codes;
use crate::context::Cx;
use crate::table::Table;

fn direction(direction: Option<&SortDirection>) -> Direction {
    match direction {
        Some(SortDirection::Descending) => Direction::Descending,
        _ => Direction::Ascending,
    }
}

fn sorted_field(kind: &SortKind) -> &FieldRef {
    match kind {
        SortKind::Computed { field, .. }
        | SortKind::Manual { field, .. }
        | SortKind::Alphabetic { field, .. }
        | SortKind::Natural { field, .. }
        | SortKind::Shelf { field, .. } => field,
    }
}

pub(crate) fn plan_orders(cx: &mut Cx<'_>, table: &Table, layers: &[Layer]) -> Vec<MemberOrder> {
    let ws = cx.ws;
    let mut discrete: Vec<FieldUse> = Vec::new();
    let in_view = table.all().map(|e| e.field.clone()).chain(
        layers
            .iter()
            .flat_map(|l| l.channels.iter().map(|c| c.field.clone())),
    );
    for field in in_view {
        if !field.continuous && !discrete.iter().any(|d| d.instance == field.instance) {
            discrete.push(field);
        }
    }
    let mut sorts: Vec<(&Sort, Option<FieldUse>)> = ws
        .sorts
        .iter()
        .map(|sort| (sort, cx.lookup(sorted_field(&sort.kind))))
        .collect();
    let mut orders = Vec::new();
    for field in &discrete {
        let position = sorts
            .iter()
            .position(|(_, f)| f.as_ref().is_some_and(|f| f.instance == field.instance));
        if let Some(position) = position {
            let (sort, _) = sorts.remove(position);
            cx.use_feature(Feature::Order);
            if let Some(order) = worksheet_order(cx, sort, field) {
                orders.push(MemberOrder {
                    field: field.clone(),
                    order,
                    source: OrderSource::Worksheet,
                });
                continue;
            }
        }
        if cx.kind(field) == Some(FieldKind::MeasureNames) {
            continue;
        }
        if let Some(order) = datasource_order(cx, field) {
            cx.use_feature(Feature::Order);
            orders.push(MemberOrder {
                field: field.clone(),
                order,
                source: OrderSource::DataSource,
            });
            continue;
        }
        orders.push(MemberOrder {
            field: field.clone(),
            order: Ordering::DataSource {
                direction: Direction::Ascending,
            },
            source: OrderSource::Default,
        });
    }
    for (sort, _) in sorts {
        cx.report(
            Feature::Order,
            SupportLevel::Approximate,
            Diagnostic::warning(
                codes::UNMATCHED_SORT,
                format!(
                    "the sort of {} names no discrete field of the view and is ignored",
                    sorted_field(&sort.kind).to_xml()
                ),
            )
            .with_node(sort.id.clone()),
        );
    }
    orders
}

fn worksheet_order(cx: &mut Cx<'_>, sort: &Sort, field: &FieldUse) -> Option<Ordering> {
    match &sort.kind {
        SortKind::Manual {
            direction: d,
            members,
            ..
        } => Some(Ordering::Manual {
            direction: direction(d.as_ref()),
            members: members.clone(),
        }),
        SortKind::Alphabetic { direction: d, .. } => Some(Ordering::Alphabetic {
            direction: direction(d.as_ref()),
        }),
        SortKind::Natural { direction: d, .. } => {
            let names = cx.kind(field) == Some(FieldKind::MeasureNames);
            natural(cx, sort, d.as_ref(), names)
        }
        SortKind::Computed {
            direction: d,
            using,
            ..
        } => by_field(cx, sort, field, d.as_ref(), using.as_ref(), false, false),
        SortKind::Shelf {
            direction: d,
            using,
            innermost,
            ..
        } => by_field(
            cx,
            sort,
            field,
            d.as_ref(),
            using.as_ref(),
            innermost.unwrap_or(false),
            true,
        ),
    }
}

/// A sort in the data source's order ("Data source order"), in its direction. For Measure
/// Names it is the order of the measures in the view, which the table lists them in without an
/// order entry; that order is not reversed yet, so a descending one is planned ascending and
/// reported.
fn natural(
    cx: &mut Cx<'_>,
    sort: &Sort,
    d: Option<&SortDirection>,
    names: bool,
) -> Option<Ordering> {
    let direction = direction(d);
    if !names {
        return Some(Ordering::DataSource { direction });
    }
    if direction == Direction::Descending {
        cx.report(
            Feature::Order,
            SupportLevel::Approximate,
            Diagnostic::info(
                codes::NAMES_NATURAL_DESCENDING,
                "Measure Names in data source order, descending, is planned ascending",
            )
            .with_node(sort.id.clone()),
        );
    }
    None
}

fn by_field(
    cx: &mut Cx<'_>,
    sort: &Sort,
    field: &FieldUse,
    d: Option<&SortDirection>,
    using: Option<&FieldRef>,
    nested: bool,
    toolbar: bool,
) -> Option<Ordering> {
    let direction = direction(d);
    match using {
        None => {
            cx.report(
                Feature::Order,
                SupportLevel::Approximate,
                Diagnostic::info(
                    codes::SORT_WITHOUT_FIELD,
                    "a sort by value names no field to sort by and is planned as alphabetic",
                )
                .with_node(sort.id.clone()),
            );
            Some(Ordering::Alphabetic { direction })
        }
        Some(reference) => match cx.lookup(reference) {
            // A field sorted by its own value is in its members' natural order.
            Some(using) if using.instance == field.instance => {
                Some(Ordering::DataSource { direction })
            }
            Some(using) => Some(Ordering::ByField {
                direction,
                using,
                nested,
                toolbar,
            }),
            None => {
                cx.report(
                    Feature::Order,
                    SupportLevel::Approximate,
                    Diagnostic::warning(
                        codes::UNMATCHED_SORT,
                        format!(
                            "the field {} a sort orders by does not resolve; the sort is ignored",
                            reference.to_xml()
                        ),
                    )
                    .with_node(sort.id.clone()),
                );
                None
            }
        },
    }
}

/// The default sort the field's data source sets for it, if any.
fn datasource_order(cx: &mut Cx<'_>, field: &FieldUse) -> Option<Ordering> {
    let instance = cx.instance(field)?;
    let base = cx.field(field)?;
    let datasource = cx
        .workbook
        .datasources
        .iter()
        .find(|ds| ds.name == instance.datasource)?;
    let sort = datasource.default_sorts.iter().find(|sort| {
        let name = &sorted_field(&sort.kind).name;
        *name == instance.name || *name == base.name
    })?;
    match &sort.kind {
        SortKind::Manual {
            direction: d,
            members,
            ..
        } => Some(Ordering::Manual {
            direction: direction(d.as_ref()),
            members: members.clone(),
        }),
        SortKind::Alphabetic { direction: d, .. } => Some(Ordering::Alphabetic {
            direction: direction(d.as_ref()),
        }),
        SortKind::Natural { direction: d, .. } => natural(cx, sort, d.as_ref(), false),
        SortKind::Computed {
            direction: d,
            using,
            ..
        }
        | SortKind::Shelf {
            direction: d,
            using,
            ..
        } => {
            let using = using.as_ref().map(|u| {
                if u.datasource.is_some() {
                    u.clone()
                } else {
                    FieldRef::new(Some(&datasource.name), &u.name)
                }
            });
            by_field(cx, sort, field, d.as_ref(), using.as_ref(), false, false)
        }
    }
}
