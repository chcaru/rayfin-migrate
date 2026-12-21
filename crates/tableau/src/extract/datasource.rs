//! Data sources: connections, relations, the logical layer, extracts and the parameters.

use rfm_ir::Diagnostic;
use rfm_ir::NodeId;
use rfm_ir::workbook::datasource::{Column, DrillPath};
use rfm_ir::workbook::datasource::{
    Connection, DataSource, Expression, Extract, FieldSortInfo, Folder, FolderItem, JoinClause,
    LogicalObject, MetadataRecord, NamedConnection, ObjectGraph, ObjectProperties, Relation,
    RelationColumn, RelationColumns, Relationship, RelationshipSetting,
};
use rfm_ir::workbook::reference::{PARAMETERS_DATASOURCE, unbracket};
use rfm_ir::workbook::{
    CalculationClass, ConnectionClass, DataType, JoinType, Parameter, RelationType, kind,
};
use roxmltree::Node;

use super::codes;
use super::cx::{self, Cx};
use super::fields;
use super::style;

/// Reads a `datasource` element. Parameters are returned separately for the `Parameters` data
/// source.
pub(crate) fn datasource<'a, 'input>(
    cx: &mut Cx<'a, 'input>,
    node: Node<'a, 'input>,
) -> Option<(DataSource, Vec<Parameter>)> {
    cx.take(node);
    let Some(name) = cx.string(node, "name") else {
        cx.missing(node, "name");
        return None;
    };
    let id = cx.unique(NodeId::root(kind::DATASOURCE, &name), node);
    let is_parameters = name == PARAMETERS_DATASOURCE;
    let mut columns = Vec::new();
    let mut column_instances = Vec::new();
    let mut groups = Vec::new();
    let parameter_owner = NodeId::root(kind::DATASOURCE, "\u{0}parameters");
    for child in cx::elements(node).collect::<Vec<_>>() {
        match cx::local(child) {
            "column" if is_parameters => {
                columns.extend(fields::column(cx, child, &parameter_owner))
            }
            "column" => columns.extend(fields::column(cx, child, &id)),
            "column-instance" => {
                column_instances.extend(fields::column_instance(cx, child, &id));
            }
            "group" => groups.extend(fields::group(cx, child, &id)),
            _ => {}
        }
    }
    let connection = cx.child(node, "connection").map(|connection| {
        self::connection(cx, connection, id.child(kind::CONNECTION, "connection"), 0)
    });
    let object_graph = cx
        .child(node, "object-graph")
        .map(|graph| object_graph(cx, graph, &id));
    let extract = cx.child(node, "extract").map(|extract| {
        cx.take(extract);
        let extract_id = cx.unique(id.child(kind::EXTRACT, "extract"), extract);
        let connection = cx.child(extract, "connection").map(|connection| {
            self::connection(
                cx,
                connection,
                extract_id.child(kind::CONNECTION, "connection"),
                0,
            )
        });
        let filters = fields::filters(cx, extract, &extract_id);
        Extract {
            location: cx.location(extract),
            id: extract_id,
            enabled: cx.bool(extract, "enabled"),
            count: cx.string(extract, "count"),
            units: cx.string(extract, "units"),
            object_id: cx.string(extract, "object-id"),
            user_specific: cx.bool(extract, "user-specific"),
            connection,
            filters,
        }
    });
    let filters = fields::filters(cx, node, &id);
    let drill_paths = cx
        .children(node, "drill-paths")
        .into_iter()
        .flat_map(|container| cx.children(container, "drill-path"))
        .collect::<Vec<_>>()
        .into_iter()
        .filter_map(|path| {
            let Some(path_name) = cx.string(path, "name") else {
                cx.missing(path, "name");
                return None;
            };
            Some(DrillPath {
                location: cx.location(path),
                id: cx.unique(id.child(kind::DRILL_PATH, &path_name), path),
                name: path_name,
                fields: cx.child_texts(path, "field"),
            })
        })
        .collect();
    let mut folders = Vec::new();
    for container in cx.children(node, "folders-common") {
        folders.extend(self::folders(cx, container, 0));
    }
    let aliases_enabled = cx
        .child(node, "aliases")
        .and_then(|aliases| cx.bool(aliases, "enabled"));
    let start_of_week = cx
        .child(node, "date-options")
        .and_then(|options| cx.string(options, "start-of-week"));
    let fiscal_year_start = cx
        .child(node, "date-options")
        .and_then(|options| cx.string(options, "fiscal-year-start"));
    let semantic_values = cx
        .children(node, "semantic-values")
        .into_iter()
        .flat_map(|container| fields::key_values(cx, container, "semantic-value"))
        .collect();
    let default_sorts = cx
        .children(node, "default-sorts")
        .into_iter()
        .flat_map(|container| fields::sorts(cx, container, &id))
        .collect();
    let field_sort = cx.child(node, "field-sort-info").map(|info| FieldSortInfo {
        order_type: cx.string(info, "field-sort-order-type"),
        fields: cx
            .children(info, "field-sort-custom-order")
            .into_iter()
            .filter_map(|order| cx.string(order, "field"))
            .collect(),
    });
    let style = style::style_child(cx, node);
    let dependencies = fields::dependencies(cx, node, &id);

    let parameters = if is_parameters {
        std::mem::take(&mut columns)
            .into_iter()
            .map(|column| parameter(cx, column))
            .collect()
    } else {
        Vec::new()
    };
    let datasource = DataSource {
        location: cx.location(node),
        id,
        caption: cx.string(node, "caption"),
        is_parameters,
        version: cx.string(node, "version"),
        inline: cx.bool(node, "inline"),
        has_connection: cx.bool(node, "hasconnection"),
        name,
        connection,
        object_graph,
        extract,
        filters,
        columns,
        column_instances,
        groups,
        drill_paths,
        folders,
        aliases_enabled,
        start_of_week,
        fiscal_year_start,
        semantic_values,
        default_sorts,
        field_sort,
        style,
        dependencies,
    };
    Some((datasource, parameters))
}

/// Converts a column of the `Parameters` data source into a parameter.
fn parameter(cx: &mut Cx<'_, '_>, column: Column) -> Parameter {
    let Column {
        location,
        name,
        caption,
        datatype,
        datatype_customized,
        role,
        field_type,
        aggregation,
        aggregate_role_from,
        semantic_role,
        hidden,
        default_format,
        alias,
        value,
        param_domain_type,
        fiscal_year_start,
        date_bin: _,
        user,
        aliases,
        calculation,
        members,
        range,
        visual_totals,
        semantic_values,
        source_field,
        default_value_field,
        id: _,
    } = column;
    let mut lost = Vec::new();
    if !semantic_values.is_empty() {
        lost.push("semantic-values");
    }
    if datatype_customized.is_some() {
        lost.push("datatype-customized");
    }
    if aggregation.is_some() {
        lost.push("aggregation");
    }
    if aggregate_role_from.is_some() {
        lost.push("aggregate-role-from");
    }
    if semantic_role.is_some() {
        lost.push("semantic-role");
    }
    if hidden {
        lost.push("hidden");
    }
    if fiscal_year_start.is_some() {
        lost.push("fiscal-year-start");
    }
    if visual_totals.is_some() {
        lost.push("visual-totals");
    }
    if !user.is_empty() {
        lost.push("user: attributes");
    }
    let formula = match calculation {
        Some(calculation) => {
            let is_plain = calculation.class == CalculationClass::Tableau
                && calculation.column.is_none()
                && calculation.bins.is_empty()
                && calculation.table_calc.is_none()
                && calculation.size.is_none();
            if !is_plain {
                lost.push("calculation other than a tableau formula");
            }
            calculation.formula
        }
        None => None,
    };
    if !lost.is_empty() {
        cx.push(
            Diagnostic::warning(
                codes::INFORMATION_LOST,
                format!(
                    "parameter {name} has settings a parameter does not keep: {}",
                    lost.join(", ")
                ),
            )
            .with_location(location.clone()),
        );
    }
    let id = NodeId::root(kind::PARAMETER, &unbracket(&name));
    Parameter {
        id,
        location,
        name,
        caption,
        datatype,
        role,
        field_type,
        value,
        formula,
        alias,
        domain_type: param_domain_type,
        members,
        aliases,
        range,
        default_format,
        domain_field: source_field,
        value_field: default_value_field,
    }
}

fn folders<'a, 'input>(
    cx: &mut Cx<'a, 'input>,
    parent: Node<'a, 'input>,
    depth: usize,
) -> Vec<Folder> {
    let mut out = Vec::new();
    for node in cx.children(parent, "folder") {
        let items = cx
            .children(node, "folder-item")
            .into_iter()
            .map(|item| FolderItem {
                name: cx.string(item, "name").unwrap_or_default(),
                kind: cx.string(item, "type"),
            })
            .collect();
        let folders = if depth >= cx.max_depth {
            if cx::elements(node).any(|child| cx::local(child) == "folder") {
                cx.too_deep(node);
            }
            Vec::new()
        } else {
            folders(cx, node, depth + 1)
        };
        out.push(Folder {
            name: cx.string(node, "name").unwrap_or_default(),
            items,
            folders,
        });
    }
    out
}

/// Reads a `connection` element.
fn connection<'a, 'input>(
    cx: &mut Cx<'a, 'input>,
    node: Node<'a, 'input>,
    id: NodeId,
    depth: usize,
) -> Connection {
    cx.take(node);
    let id = cx.unique(id, node);
    let class = cx
        .vocab(
            node,
            "class",
            ConnectionClass::from_xml,
            ConnectionClass::is_unknown,
        )
        .unwrap_or_else(|| ConnectionClass::Unknown(String::new()));
    let mut named_connections = Vec::new();
    for container in cx.children(node, "named-connections") {
        for named in cx.children(container, "named-connection") {
            let name = cx.string(named, "name").unwrap_or_default();
            let caption = cx.string(named, "caption");
            let Some(inner) = cx.child(named, "connection") else {
                cx.missing(named, "connection");
                continue;
            };
            if depth >= cx.max_depth {
                cx.too_deep(named);
                continue;
            }
            let connection = connection(cx, inner, id.child(kind::CONNECTION, &name), depth + 1);
            named_connections.push(NamedConnection {
                name,
                caption,
                connection,
            });
        }
    }
    let relations = cx
        .children(node, "relation")
        .into_iter()
        .map(|relation| self::relation(cx, relation, 0))
        .collect();
    let mut column_map = Vec::new();
    for cols in cx.children(node, "cols") {
        column_map.extend(fields::key_values(cx, cols, "map"));
    }
    let mut metadata_records = Vec::new();
    for container in cx.children(node, "metadata-records") {
        for record in cx.children(container, "metadata-record") {
            metadata_records.push(metadata_record(cx, record));
        }
    }
    Connection {
        location: cx.location(node),
        id,
        class,
        server: cx.string(node, "server"),
        port: cx.string(node, "port"),
        dbname: cx.string(node, "dbname"),
        schema: cx.string(node, "schema"),
        tablename: cx.string(node, "tablename"),
        directory: cx.string(node, "directory"),
        filename: cx.string(node, "filename"),
        warehouse: cx.string(node, "warehouse"),
        named_connections,
        relations,
        column_map,
        metadata_records,
    }
}

fn metadata_record<'a, 'input>(cx: &mut Cx<'a, 'input>, node: Node<'a, 'input>) -> MetadataRecord {
    let mut values = std::collections::BTreeMap::new();
    let mut elements = Vec::new();
    for child in cx::elements(node) {
        if child.attributes().len() == 0 && cx::elements(child).next().is_none() {
            cx.take(child);
            values.insert(cx::local(child).to_owned(), cx::text(child));
        } else {
            elements.push(cx.generic(child, 0));
        }
    }
    MetadataRecord {
        class: cx.string(node, "class").unwrap_or_default(),
        values,
        elements,
    }
}

/// Reads a `relation` element.
fn relation<'a, 'input>(cx: &mut Cx<'a, 'input>, node: Node<'a, 'input>, depth: usize) -> Relation {
    cx.take(node);
    let kind = cx
        .vocab(
            node,
            "type",
            RelationType::from_xml,
            RelationType::is_unknown,
        )
        .unwrap_or_else(|| RelationType::Unknown(String::new()));
    let sql = (kind == RelationType::Text)
        .then(|| cx::text(node))
        .filter(|sql| !sql.trim().is_empty());
    let clauses = cx
        .children(node, "clause")
        .into_iter()
        .map(|clause| JoinClause {
            kind: cx.string(clause, "type").unwrap_or_default(),
            expression: cx
                .child(clause, "expression")
                .map(|expression| self::expression(cx, expression, 0)),
        })
        .collect();
    let columns = cx.child(node, "columns").map(|columns| RelationColumns {
        settings: cx.attrs_named(
            columns,
            &[
                "character-set",
                "gridOrigin",
                "header",
                "locale",
                "outcome",
                "separator",
            ],
        ),
        columns: cx
            .children(columns, "column")
            .into_iter()
            .map(|column| RelationColumn {
                name: cx.string(column, "name").unwrap_or_default(),
                datatype: cx.vocab(column, "datatype", DataType::from_xml, DataType::is_unknown),
                ordinal: cx.string(column, "ordinal"),
                date_parse_format: cx.string(column, "date-parse-format"),
            })
            .collect(),
    });
    let children = if depth >= cx.max_depth {
        if cx::elements(node).any(|child| cx::local(child) == "relation") {
            cx.too_deep(node);
        }
        Vec::new()
    } else {
        cx.children(node, "relation")
            .into_iter()
            .map(|child| relation(cx, child, depth + 1))
            .collect()
    };
    Relation {
        kind,
        name: cx.string(node, "name"),
        connection: cx.string(node, "connection"),
        table: cx.string(node, "table"),
        join: cx.vocab(node, "join", JoinType::from_xml, JoinType::is_unknown),
        sql,
        clauses,
        columns,
        children,
    }
}

fn expression<'a, 'input>(
    cx: &mut Cx<'a, 'input>,
    node: Node<'a, 'input>,
    depth: usize,
) -> Expression {
    cx.take(node);
    let operands = if depth >= cx.max_depth {
        if cx::elements(node).next().is_some() {
            cx.too_deep(node);
        }
        Vec::new()
    } else {
        cx.children(node, "expression")
            .into_iter()
            .map(|child| expression(cx, child, depth + 1))
            .collect()
    };
    Expression {
        op: cx.string(node, "op").unwrap_or_default(),
        operands,
    }
}

fn object_graph<'a, 'input>(
    cx: &mut Cx<'a, 'input>,
    node: Node<'a, 'input>,
    datasource: &NodeId,
) -> ObjectGraph {
    let mut objects = Vec::new();
    for container in cx.children(node, "objects") {
        for object in cx.children(container, "object") {
            let object_id = cx.string(object, "id").unwrap_or_default();
            let id = cx.unique(datasource.child(kind::OBJECT, &object_id), object);
            let properties = cx
                .children(object, "properties")
                .into_iter()
                .map(|properties| ObjectProperties {
                    context: cx.string(properties, "context"),
                    relation: cx
                        .child(properties, "relation")
                        .map(|relation| self::relation(cx, relation, 0)),
                })
                .collect();
            objects.push(LogicalObject {
                location: cx.location(object),
                id,
                object_id,
                caption: cx.string(object, "caption"),
                properties,
            });
        }
    }
    let mut relationships = Vec::new();
    for container in cx.children(node, "relationships") {
        for relationship in cx.children(container, "relationship") {
            relationships.push(relationship_at(cx, relationship));
        }

        fn relationship_at<'a, 'input>(
            cx: &mut Cx<'a, 'input>,
            node: Node<'a, 'input>,
        ) -> Relationship {
            let expr = cx.child(node, "expression");
            let first = cx.child(node, "first-end-point");
            let second = cx.child(node, "second-end-point");
            let attributes = |cx: &mut Cx<'a, 'input>, at, except| {
                cx.ordered_attrs(at, except)
                    .into_iter()
                    .map(move |(attribute, value)| RelationshipSetting {
                        element: cx::local(at).to_owned(),
                        attribute: Some(attribute),
                        value: Some(value),
                    })
            };
            let mut settings: Vec<_> = attributes(cx, node, None).collect();
            let extra_child = |cx: &mut Cx<'a, 'input>, child: Node<'a, 'input>| {
                cx.take(child);
                RelationshipSetting {
                    element: child.tag_name().name().to_owned(),
                    attribute: None,
                    value: None,
                }
            };
            for child in cx::elements(node) {
                if Some(child) == first || Some(child) == second {
                    settings.extend(attributes(cx, child, Some("object-id")));
                    settings.extend(cx::elements(child).map(|child| extra_child(cx, child)));
                } else if Some(child) != expr {
                    settings.push(extra_child(cx, child));
                }
            }
            Relationship {
                expression: expr.map(|expr| expression(cx, expr, 0)),
                first: first.and_then(|end| cx.string(end, "object-id")),
                second: second.and_then(|end| cx.string(end, "object-id")),
                settings,
            }
        }
    }
    ObjectGraph {
        objects,
        relationships,
    }
}
