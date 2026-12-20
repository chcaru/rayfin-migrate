//! Fields: columns, column instances, groups, filters, sorts and dependency blocks.

use rfm_ir::NodeId;
use rfm_ir::workbook::datasource::{
    Calculation, CategoricalBin, Column, ColumnInstance, DataSourceUse, Dependency, Group,
    GroupKind, Member, QuickOptions, TableCalc, TableCalcSort, ValueRange,
};
use rfm_ir::workbook::kind;
use rfm_ir::workbook::reference::unbracket;
use rfm_ir::workbook::worksheet::{Filter, GroupFilter, RelativeDate, Sort, SortKind};
use rfm_ir::workbook::{
    Aggregation, CalculationClass, DataType, Derivation, FieldRef, FieldType, FilterClass,
    GroupFilterFunction, KeyValue, OrderingType, ParamDomainType, Pivot, Role, SortDirection,
    TableCalcType,
};
use roxmltree::Node;

use super::codes;
use super::cx::{self, Cx};
use super::style;

/// Reads a field reference attribute (`[ds].[name]` or `[name]`); malformed values are
/// reported and read as absent.
pub(crate) fn field_attr<'a, 'input>(
    cx: &mut Cx<'a, 'input>,
    node: Node<'a, 'input>,
    name: &str,
) -> Option<FieldRef> {
    let value = cx.attr(node, name)?;
    parse_field(cx, node, value)
}

/// Parses a field reference; a malformed value is reported.
pub(crate) fn parse_field(
    cx: &mut Cx<'_, '_>,
    node: Node<'_, '_>,
    value: &str,
) -> Option<FieldRef> {
    let parsed = FieldRef::parse(value.trim());
    if parsed.is_none() {
        cx.warn(
            codes::FIELD_SYNTAX,
            format!(
                "<{}> refers to {value:?}, which is not a field reference",
                cx::local(node)
            ),
            node,
        );
    }
    parsed
}

/// The text of every `column` child, as field references (`slices`, `show-full-range`).
pub(crate) fn column_texts<'a, 'input>(
    cx: &mut Cx<'a, 'input>,
    parent: Node<'a, 'input>,
) -> Vec<FieldRef> {
    let mut out = Vec::new();
    for column in cx.children(parent, "column") {
        let value = cx::text(column);
        if let Some(field) = parse_field(cx, column, &value) {
            out.push(field);
        }
    }
    out
}

/// Reads a `column` element.
pub(crate) fn column<'a, 'input>(
    cx: &mut Cx<'a, 'input>,
    node: Node<'a, 'input>,
    owner: &NodeId,
) -> Option<Column> {
    cx.take(node);
    let Some(name) = cx.string(node, "name") else {
        cx.missing(node, "name");
        return None;
    };
    let id = cx.unique(owner.child(kind::COLUMN, &unbracket(&name)), node);
    let mut aliases = Vec::new();
    for container in cx.children(node, "aliases") {
        aliases.extend(key_values(cx, container, "alias"));
    }
    let mut members = Vec::new();
    for container in cx.children(node, "members") {
        for member in cx.children(container, "member") {
            members.push(Member {
                value: cx.string(member, "value").unwrap_or_default(),
                alias: cx.string(member, "alias"),
            });
        }
    }
    let range = cx.child(node, "range").map(|range| ValueRange {
        min: cx.string(range, "min"),
        max: cx.string(range, "max"),
        granularity: cx.string(range, "granularity"),
    });
    let calculation = cx
        .child(node, "calculation")
        .map(|calculation| self::calculation(cx, calculation));
    let semantic_values = cx
        .children(node, "semantic-values")
        .into_iter()
        .flat_map(|container| key_values(cx, container, "semantic-value"))
        .collect();
    let user = cx.user_attrs(node);
    let date_bin = (user.get("ui-builder").map(String::as_str) == Some("date-bin-builder"))
        .then(|| user.get("agg-type"))
        .flatten()
        .map(|agg| Derivation::from_xml(agg))
        .filter(|d| !d.is_unknown());
    Some(Column {
        location: cx.location(node),
        id,
        name,
        caption: cx.string(node, "caption"),
        datatype: cx.vocab(node, "datatype", DataType::from_xml, DataType::is_unknown),
        datatype_customized: cx.bool(node, "datatype-customized"),
        role: cx.vocab(node, "role", Role::from_xml, Role::is_unknown),
        field_type: cx.vocab(node, "type", FieldType::from_xml, FieldType::is_unknown),
        aggregation: cx.vocab(
            node,
            "aggregation",
            Aggregation::from_xml,
            Aggregation::is_unknown,
        ),
        aggregate_role_from: cx.string(node, "aggregate-role-from"),
        semantic_role: cx.string(node, "semantic-role"),
        hidden: cx.bool(node, "hidden").unwrap_or(false),
        default_format: cx.string(node, "default-format"),
        alias: cx.string(node, "alias"),
        value: cx.string(node, "value"),
        param_domain_type: cx.vocab(
            node,
            "param-domain-type",
            ParamDomainType::from_xml,
            ParamDomainType::is_unknown,
        ),
        fiscal_year_start: cx.string(node, "fiscal-year-start"),
        date_bin,
        user,
        aliases,
        calculation,
        members,
        range,
        visual_totals: cx.string(node, "visual-totals"),
        semantic_values,
        source_field: field_attr(cx, node, "source-field"),
        default_value_field: field_attr(cx, node, "default-value-field"),
    })
}

/// Reads `key`/`value` pairs from the children with a tag.
pub(crate) fn key_values<'a, 'input>(
    cx: &mut Cx<'a, 'input>,
    parent: Node<'a, 'input>,
    tag: &str,
) -> Vec<KeyValue> {
    key_values_named(cx, parent, tag, "key", "value")
}

/// Reads pairs from the children with a tag, with the key and value in the named attributes.
pub(crate) fn key_values_named<'a, 'input>(
    cx: &mut Cx<'a, 'input>,
    parent: Node<'a, 'input>,
    tag: &str,
    key: &str,
    value: &str,
) -> Vec<KeyValue> {
    cx.children(parent, tag)
        .into_iter()
        .map(|node| KeyValue {
            key: cx.string(node, key).unwrap_or_default(),
            value: cx.string(node, value).unwrap_or_default(),
        })
        .collect()
}

fn calculation<'a, 'input>(cx: &mut Cx<'a, 'input>, node: Node<'a, 'input>) -> Calculation {
    let class = cx
        .vocab(
            node,
            "class",
            CalculationClass::from_xml,
            CalculationClass::is_unknown,
        )
        .unwrap_or_else(|| CalculationClass::Unknown(String::new()));
    let bins = cx
        .children(node, "bin")
        .into_iter()
        .map(|bin| CategoricalBin {
            value: cx.string(bin, "value"),
            default_name: cx.string(bin, "default-name"),
            members: cx.child_texts(bin, "value"),
        })
        .collect();
    let table_calc = cx.child(node, "table-calc").and_then(|table_calc| {
        cx.vocab(
            table_calc,
            "ordering-type",
            OrderingType::from_xml,
            OrderingType::is_unknown,
        )
    });
    Calculation {
        class,
        formula: cx.string(node, "formula"),
        column: cx.string(node, "column"),
        size: cx.string(node, "size"),
        size_parameter: cx.string(node, "size-parameter"),
        peg: cx.string(node, "peg"),
        decimals: cx.string(node, "decimals"),
        new_bin: cx.bool(node, "new-bin"),
        bins,
        default: cx.string(node, "default"),
        table_calc,
    }
}

/// Reads a `column-instance` element.
pub(crate) fn column_instance<'a, 'input>(
    cx: &mut Cx<'a, 'input>,
    node: Node<'a, 'input>,
    owner: &NodeId,
) -> Option<ColumnInstance> {
    cx.take(node);
    let Some(name) = cx.string(node, "name") else {
        cx.missing(node, "name");
        return None;
    };
    let id = cx.unique(owner.child(kind::COLUMN_INSTANCE, &unbracket(&name)), node);
    let table_calcs = cx
        .children(node, "table-calc")
        .into_iter()
        .map(|table_calc| TableCalc {
            field: field_attr(cx, table_calc, "field"),
            calc_type: cx.vocab(
                table_calc,
                "type",
                TableCalcType::from_xml,
                TableCalcType::is_unknown,
            ),
            ordering_type: cx.vocab(
                table_calc,
                "ordering-type",
                OrderingType::from_xml,
                OrderingType::is_unknown,
            ),
            ordering_field: field_attr(cx, table_calc, "ordering-field"),
            aggregation: cx.string(table_calc, "aggregation"),
            addressing: cx
                .children(table_calc, "order")
                .into_iter()
                .filter_map(|order| field_attr(cx, order, "field"))
                .collect(),
            sort: cx.child(table_calc, "sort").map(|sort| TableCalcSort {
                direction: cx.vocab(
                    sort,
                    "direction",
                    SortDirection::from_xml,
                    SortDirection::is_unknown,
                ),
                using: field_attr(cx, sort, "using"),
            }),
            options: QuickOptions {
                diff: cx.string(table_calc, "diff-options"),
                address: cx
                    .children(table_calc, "address")
                    .into_iter()
                    .flat_map(|address| cx.child_texts(address, "value"))
                    .collect(),
                level_address: field_attr(cx, table_calc, "level-address"),
                rank: cx.string(table_calc, "rank-options"),
                from: cx.string(table_calc, "from"),
                to: cx.string(table_calc, "to"),
                window: cx.string(table_calc, "window-options"),
            },
        })
        .collect();
    Some(ColumnInstance {
        location: cx.location(node),
        id,
        column: cx.string(node, "column").unwrap_or_default(),
        derivation: cx.vocab(
            node,
            "derivation",
            Derivation::from_xml,
            Derivation::is_unknown,
        ),
        pivot: cx.vocab(node, "pivot", Pivot::from_xml, Pivot::is_unknown),
        field_type: cx.vocab(node, "type", FieldType::from_xml, FieldType::is_unknown),
        forecast_column_base: cx.string(node, "forecast-column-base"),
        forecast_column_type: cx.string(node, "forecast-column-type"),
        name,
        table_calcs,
        visual_totals: cx.string(node, "visual-totals"),
    })
}

/// Reads a `group` element.
pub(crate) fn group<'a, 'input>(
    cx: &mut Cx<'a, 'input>,
    node: Node<'a, 'input>,
    owner: &NodeId,
) -> Option<Group> {
    cx.take(node);
    let Some(name) = cx.string(node, "name") else {
        cx.missing(node, "name");
        return None;
    };
    let id = cx.unique(owner.child(kind::GROUP, &unbracket(&name)), node);
    let user = cx.user_attrs(node);
    let filter = cx
        .child(node, "groupfilter")
        .map(|filter| group_filter(cx, filter, 0));
    let kind = match (
        user.get("ui-builder").map(String::as_str),
        user.get("auto-column").map(String::as_str),
    ) {
        (Some("filter-group"), _) => GroupKind::Set,
        (_, Some("sheet_link")) => GroupKind::ActionFilter,
        (_, Some("include")) => GroupKind::Inclusions,
        (_, Some("exclude")) => GroupKind::Exclusions,
        _ if filter
            .as_ref()
            .is_some_and(|filter| filter.function == GroupFilterFunction::Crossjoin) =>
        {
            GroupKind::CombinedField
        }
        _ => GroupKind::Other,
    };
    Some(Group {
        location: cx.location(node),
        id,
        caption: cx.string(node, "caption"),
        kind,
        hidden: cx.bool(node, "hidden").unwrap_or(false),
        name_style: cx.string(node, "name-style"),
        name,
        user,
        filter,
    })
}

/// Reads a `groupfilter` tree.
pub(crate) fn group_filter<'a, 'input>(
    cx: &mut Cx<'a, 'input>,
    node: Node<'a, 'input>,
    depth: usize,
) -> GroupFilter {
    cx.take(node);
    let function = cx
        .vocab(
            node,
            "function",
            GroupFilterFunction::from_xml,
            GroupFilterFunction::is_unknown,
        )
        .unwrap_or_else(|| GroupFilterFunction::Unknown(String::new()));
    let children = if depth >= cx.max_depth {
        if cx::elements(node).next().is_some() {
            cx.too_deep(node);
        }
        Vec::new()
    } else {
        cx.children(node, "groupfilter")
            .into_iter()
            .map(|child| group_filter(cx, child, depth + 1))
            .collect()
    };
    GroupFilter {
        function,
        level: cx.string(node, "level"),
        member: cx.string(node, "member"),
        from: cx.string(node, "from"),
        to: cx.string(node, "to"),
        count: cx.string(node, "count"),
        end: cx.string(node, "end"),
        direction: cx.string(node, "direction"),
        expression: cx.string(node, "expression"),
        units: cx.string(node, "units"),
        user: cx.user_attrs(node),
        children,
    }
}

fn has_action_marker(filter: &GroupFilter) -> bool {
    filter.user.contains_key("ui-action-filter") || filter.children.iter().any(has_action_marker)
}

/// Reads the `filter` children of `parent`.
pub(crate) fn filters<'a, 'input>(
    cx: &mut Cx<'a, 'input>,
    parent: Node<'a, 'input>,
    owner: &NodeId,
) -> Vec<Filter> {
    filters_named(cx, parent, owner, "")
}

/// Reads the `filter` children of `parent`, the `n`th (from 1) with the id
/// `owner/filter:{prefix}{n}`.
pub(crate) fn filters_named<'a, 'input>(
    cx: &mut Cx<'a, 'input>,
    parent: Node<'a, 'input>,
    owner: &NodeId,
    prefix: &str,
) -> Vec<Filter> {
    let mut out = Vec::new();
    for (position, node) in cx.children(parent, "filter").into_iter().enumerate() {
        let Some(field) = field_attr(cx, node, "column") else {
            if cx.attr(node, "column").is_none() {
                cx.missing(node, "column");
            }
            continue;
        };
        let id = cx.unique(
            owner.child(kind::FILTER, &format!("{prefix}{}", position + 1)),
            node,
        );
        let class = cx
            .vocab(
                node,
                "class",
                FilterClass::from_xml,
                FilterClass::is_unknown,
            )
            .unwrap_or_else(|| FilterClass::Unknown(String::new()));
        let relative = class == FilterClass::RelativeDate;
        let selection = cx
            .child(node, "groupfilter")
            .map(|filter| group_filter(cx, filter, 0));
        let min = cx
            .child_text(node, "min")
            .or_else(|| cx.string(node, "min"));
        let max = cx
            .child_text(node, "max")
            .or_else(|| cx.string(node, "max"));
        out.push(Filter {
            location: cx.location(node),
            id,
            class,
            field,
            context: cx.bool(node, "context").unwrap_or(false),
            filter_group: cx.string(node, "filter-group"),
            included_values: cx.string(node, "included-values"),
            min,
            max,
            from_action: selection.as_ref().is_some_and(has_action_marker),
            selection,
            relative_date: relative.then(|| RelativeDate {
                // Newer workbooks write `period-type-v2`, alone for months; where both are
                // written they agree.
                period_type: cx
                    .string(node, "period-type-v2")
                    .or_else(|| cx.string(node, "period-type")),
                first_period: cx.int(node, "first-period"),
                last_period: cx.int(node, "last-period"),
                anchor: cx
                    .string(node, "period-anchor")
                    .or_else(|| cx.string(node, "anchor")),
                include_future: cx.bool(node, "include-future"),
            }),
            include_null: cx.bool(node, "include-null"),
            shown_as_control: false,
            hidden: cx.string(node, "kind").as_deref() == Some("hide"),
        });
    }
    out
}

/// Reads `computed-sort`, `manual-sort`, `alphabetic-sort`, `natural-sort` and
/// `shelf-sorts/shelf-sort-v2` children, in document order. Workbooks of version 10.5 and
/// earlier write each of the first four as `<sort class='computed'|'manual'|'alphabetic'|
/// 'natural'>`, with the same attributes and children, read the same; a `sort` of another class
/// is left unread, so it is reported.
pub(crate) fn sorts<'a, 'input>(
    cx: &mut Cx<'a, 'input>,
    parent: Node<'a, 'input>,
    owner: &NodeId,
) -> Vec<Sort> {
    let mut nodes = Vec::new();
    for child in cx::elements(parent) {
        match cx::local(child) {
            "computed-sort" | "manual-sort" | "alphabetic-sort" | "natural-sort" => {
                nodes.push(child);
            }
            "sort" if sort_class(cx.attr(child, "class")).is_some() => nodes.push(child),
            "shelf-sorts" => {
                cx.take(child);
                nodes.extend(cx.children(child, "shelf-sort-v2"));
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    for node in nodes {
        cx.take(node);
        let direction = cx.vocab(
            node,
            "direction",
            SortDirection::from_xml,
            SortDirection::is_unknown,
        );
        let form = match cx::local(node) {
            "sort" => sort_class(cx.attr(node, "class")).unwrap_or_default(),
            other => other,
        };
        let kind = match form {
            "computed-sort" => field_attr(cx, node, "column").map(|field| SortKind::Computed {
                field,
                direction,
                using: field_attr(cx, node, "using"),
            }),
            "manual-sort" => {
                let mut members = Vec::new();
                for dictionary in cx.children(node, "dictionary") {
                    members.extend(cx.child_texts(dictionary, "bucket"));
                }
                field_attr(cx, node, "column").map(|field| SortKind::Manual {
                    field,
                    direction,
                    members,
                })
            }
            "alphabetic-sort" => field_attr(cx, node, "column")
                .map(|field| SortKind::Alphabetic { field, direction }),
            "natural-sort" => {
                field_attr(cx, node, "column").map(|field| SortKind::Natural { field, direction })
            }
            _ => field_attr(cx, node, "dimension-to-sort").map(|field| SortKind::Shelf {
                field,
                direction,
                using: field_attr(cx, node, "measure-to-sort-by"),
                shelf: cx.string(node, "shelf"),
                innermost: cx.bool(node, "is-on-innermost-dimension"),
            }),
        };
        match kind {
            Some(kind) => {
                let position = out.len() + 1;
                let id = cx.unique(owner.child(kind::SORT, &position.to_string()), node);
                out.push(Sort {
                    location: cx.location(node),
                    id,
                    kind,
                });
            }
            None => {
                cx.missing(node, "field");
            }
        }
    }
    out
}

/// The element a `<sort class='…'>` of workbooks of version 10.5 and earlier is the older form
/// of, for the classes that are read.
fn sort_class(class: Option<&str>) -> Option<&'static str> {
    match class? {
        "computed" => Some("computed-sort"),
        "manual" => Some("manual-sort"),
        "alphabetic" => Some("alphabetic-sort"),
        "natural" => Some("natural-sort"),
        _ => None,
    }
}

/// Reads the `datasources/datasource` children of `parent`.
pub(crate) fn datasource_uses<'a, 'input>(
    cx: &mut Cx<'a, 'input>,
    parent: Node<'a, 'input>,
) -> Vec<DataSourceUse> {
    let mut out = Vec::new();
    for container in cx.children(parent, "datasources") {
        for node in cx.children(container, "datasource") {
            out.push(DataSourceUse {
                name: cx.string(node, "name").unwrap_or_default(),
                caption: cx.string(node, "caption"),
            });
        }
    }
    out
}

/// Reads the `datasource-dependencies` children of `parent`.
pub(crate) fn dependencies<'a, 'input>(
    cx: &mut Cx<'a, 'input>,
    parent: Node<'a, 'input>,
    owner: &NodeId,
) -> Vec<Dependency> {
    let mut out = Vec::new();
    for node in cx.children(parent, "datasource-dependencies") {
        let Some(datasource) = cx.string(node, "datasource") else {
            cx.missing(node, "datasource");
            continue;
        };
        let id = cx.unique(owner.child(kind::DEPENDENCY, &datasource), node);
        let mut columns = Vec::new();
        let mut column_instances = Vec::new();
        let mut groups = Vec::new();
        for child in cx::elements(node).collect::<Vec<_>>() {
            match cx::local(child) {
                "column" => columns.extend(column(cx, child, &id)),
                "column-instance" => column_instances.extend(column_instance(cx, child, &id)),
                "group" => groups.extend(group(cx, child, &id)),
                _ => {}
            }
        }
        let style = style::style_child(cx, node);
        out.push(Dependency {
            location: cx.location(node),
            id,
            datasource,
            columns,
            column_instances,
            groups,
            style,
        });
    }
    out
}
