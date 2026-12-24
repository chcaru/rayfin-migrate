use std::collections::{BTreeMap, BTreeSet};

use rfm_ir::DiagnosticCode;
use serde::Serialize;

use crate::statement::projection::{self, Item, Order};
use crate::{codes, inventory::ExternalSource};

use super::super::{
    Bundle, FindingDetail, ObjectId, ObjectKind, Query, QueryId, QueryKind, QueryNotRunReason,
    ReadBudget, ReadFailureObject, TableId, ValueType,
};
use super::{
    SqlType, is_zero,
    plan::{TablePlan, bad_name, name_key},
};

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct QueryReport {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<QueryId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    kind: Option<QueryKind>,
    pub state: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<TableId>,
    #[serde(skip_serializing_if = "is_zero")]
    pub rows: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub live: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    expanded_columns: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reads_calculated_field: Option<bool>,
    pub reasons: Vec<Issue>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    order_by: Vec<SortKey>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    saved_order_by: Vec<SortKey>,
}

impl QueryReport {
    pub fn withhold(&mut self, reason: Issue) {
        self.source = None;
        self.rows = 0;
        self.clear_projection();
        self.reasons.push(reason);
    }

    fn clear_projection(&mut self) {
        self.expanded_columns = None;
        self.reads_calculated_field = None;
        self.order_by.clear();
        self.saved_order_by.clear();
        self.reasons.retain(|r| r.code != codes::SQL_QUERY_ORDER);
    }
}

#[derive(Debug, Serialize)]
pub(super) struct Issue {
    pub code: DiagnosticCode,
    pub cause: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    source: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    field: Option<String>,
}

impl Issue {
    pub fn new(code: DiagnosticCode, cause: &'static str) -> Self {
        Self {
            code,
            cause,
            source: None,
            field: None,
        }
    }

    fn at_source(mut self, name: &str) -> Self {
        self.source = Some(name.to_owned());
        self
    }

    fn at_field(mut self, name: &str) -> Self {
        if !unsafe_name(name) {
            self.field = Some(name.to_owned());
        }
        self
    }

    fn syntax(cause: &'static str) -> Self {
        Self::new(
            match cause {
                "action" => codes::SQL_QUERY_KIND,
                "parameter" | "controlReference" => codes::SQL_QUERY_PARAMETER,
                "externalSource" => codes::SQL_QUERY_SOURCE,
                "expression" | "projection" => codes::SQL_QUERY_PROJECTION,
                "identifier" => codes::SQL_QUERY_SCHEMA,
                _ => codes::SQL_QUERY_SYNTAX,
            },
            cause,
        )
    }
}

#[derive(Debug, Serialize)]
struct SortKey {
    field: String,
    descending: bool,
    exposed: bool,
}

pub(super) struct View<'a> {
    pub query: &'a Query,
    pub table: TableId,
    pub fields: Vec<usize>,
}

type Admission<'a> = (BTreeMap<QueryId, View<'a>>, Vec<QueryReport>);

fn names<'a, T>(
    entries: impl Iterator<Item = (&'a str, T)>,
) -> BTreeMap<String, Option<(&'a str, T)>> {
    let mut map = BTreeMap::new();
    for (name, value) in entries {
        map.entry(name_key(name))
            .and_modify(|slot| *slot = None)
            .or_insert(Some((name, value)));
    }
    map
}

fn same(input: &str, name: &str) -> bool {
    input == name || input.eq_ignore_ascii_case(name)
}

pub(super) fn admit<'a>(
    bundle: &'a Bundle,
    plans: &BTreeMap<TableId, TablePlan<'a>>,
    budget: &ReadBudget,
) -> Admission<'a> {
    let oracle = &bundle.oracle;
    let sources = names(
        oracle
            .tables
            .iter()
            .map(|t| (t.name.as_str(), Some(t.id)))
            .chain(oracle.links.iter().map(|t| (t.name.as_str(), None)))
            .chain(oracle.queries.iter().map(|q| (q.name.as_str(), None))),
    );
    let queries = names(oracle.queries.iter().map(|q| (q.name.as_str(), q.id)));
    let parts = bundle
        .package
        .inventory
        .queries
        .iter()
        .filter_map(|q| q.as_read())
        .map(|q| (q.name.as_str(), q))
        .collect::<BTreeMap<_, _>>();
    let mut result = BTreeMap::new();
    let mut reports = Vec::new();
    let mut redacted = BTreeSet::new();
    let mut unavailable = BTreeMap::new();
    for finding in &oracle.findings {
        match finding.detail {
            FindingDetail::SourceRedacted { query, .. } => {
                redacted.insert(query);
            }
            FindingDetail::ResultTooLarge { query, .. } => {
                unavailable.insert(query, "resultTooLarge");
            }
            FindingDetail::ValueTooLarge {
                object: ObjectId::Query { query },
                ..
            } => {
                unavailable.insert(query, "valueTooLarge");
            }
            FindingDetail::RowTooLarge {
                object: ObjectId::Query { query },
                ..
            } => {
                unavailable.insert(query, "rowTooLarge");
            }
            FindingDetail::QueryNotRun { query, reason } => {
                let cause = match reason {
                    QueryNotRunReason::Parameters => "parameters",
                    QueryNotRunReason::Action => "actionNotRun",
                    QueryNotRunReason::DataDefinition => "dataDefinition",
                    QueryNotRunReason::PassThrough => "passThrough",
                    QueryNotRunReason::Crosstab => "crosstab",
                    QueryNotRunReason::ColumnType => "columnType",
                    QueryNotRunReason::UnknownKind => "unknownKind",
                    QueryNotRunReason::EngineNotSandboxed => "engineNotSandboxed",
                    QueryNotRunReason::Failed { .. } => "failed",
                    QueryNotRunReason::ExternalSource => {
                        redacted.insert(query);
                        "externalSourceNotRun"
                    }
                };
                unavailable.entry(query).or_insert(cause);
            }
            _ => {}
        }
    }
    for q in &oracle.queries {
        let mut report = report(&q.name, Some(q.id));
        report.kind = q.kind;
        if q.kind != Some(QueryKind::Select) {
            report
                .reasons
                .push(Issue::new(codes::SQL_QUERY_KIND, "kind"));
        }
        if q.result.is_none() {
            report.reasons.push(Issue::new(
                codes::SQL_QUERY_NO_RESULT,
                unavailable.get(&q.id).copied().unwrap_or("noResult"),
            ));
        }
        match q.parameters.as_deref() {
            Some([]) => {}
            Some(_) => report
                .reasons
                .push(Issue::new(codes::SQL_QUERY_PARAMETER, "parameter")),
            None => report.reasons.push(Issue::new(
                codes::SQL_QUERY_PARAMETER,
                "parameterMetadataUnknown",
            )),
        }
        let part = parts.get(q.name.as_str()).copied();
        if q.connection.is_some()
            || part.is_some_and(|p| {
                p.has_connection_string || p.external_source == ExternalSource::External
            })
            || redacted.contains(&q.id)
        {
            report
                .reasons
                .push(Issue::new(codes::SQL_QUERY_SOURCE, "externalSource"));
        }
        match part {
            None => report
                .reasons
                .push(Issue::new(codes::SQL_QUERY_SYNTAX, "queryPartAbsent")),
            Some(p) if p.saved_filter => report
                .reasons
                .push(Issue::new(codes::SQL_QUERY_SYNTAX, "savedFilter")),
            Some(_) => {}
        }
        if q.name.starts_with('#')
            || unsafe_name(&q.name)
            || queries.get(&name_key(&q.name)).is_none_or(Option::is_none)
        {
            report
                .reasons
                .push(Issue::new(codes::SQL_QUERY_SCHEMA, "name"));
        }
        match projection::parse(budget, &q.sql) {
            Ok(ast) => {
                let source = match sources.get(&name_key(ast.table)) {
                    None => Err("sourceAbsent"),
                    Some(None) => Err("sourceAmbiguous"),
                    Some(Some((name, _)))
                        if !same(ast.table, name)
                            || unsafe_name(name)
                            || name.starts_with(['#', '~'])
                            || name
                                .get(..4)
                                .is_some_and(|p| p.eq_ignore_ascii_case("MSys")) =>
                    {
                        Err("sourceName")
                    }
                    Some(Some((_, None))) => Err("sourceNotLocalTable"),
                    Some(Some((_, Some(id)))) => plans
                        .get(id)
                        .filter(|plan| plan.reasons.is_empty())
                        .ok_or("sourceNotCarried"),
                };
                match source {
                    Ok(plan) => {
                        if let Some(schema) = &q.result {
                            match bind(
                                ast,
                                plan,
                                &schema.columns,
                                part.and_then(|p| p.saved_sort.as_deref()),
                                budget,
                                &mut report,
                            ) {
                                Ok(fields)
                                    if report
                                        .reasons
                                        .iter()
                                        .all(|r| r.code == codes::SQL_QUERY_ORDER) =>
                                {
                                    report.source = Some(plan.table.id);
                                    report.rows = schema.count;
                                    result.insert(
                                        q.id,
                                        View {
                                            query: q,
                                            table: plan.table.id,
                                            fields,
                                        },
                                    );
                                }
                                Ok(_) => {}
                                Err(reason) => report.reasons.push(reason),
                            }
                        }
                    }
                    Err(cause) => {
                        let mut issue = Issue::new(codes::SQL_QUERY_SOURCE, cause);
                        if !unsafe_name(ast.table) {
                            issue = issue.at_source(ast.table);
                        }
                        report.reasons.push(issue);
                    }
                }
            }
            Err(reason) if q.kind == Some(QueryKind::Select) => {
                report.reasons.push(Issue::syntax(reason))
            }
            Err(_) => {}
        }
        if !result.contains_key(&q.id) {
            report.clear_projection();
        }
        let mut distinct = BTreeSet::new();
        report
            .reasons
            .retain(|r| distinct.insert((r.code.clone(), r.cause)));
        reports.push(report);
    }
    for finding in &oracle.findings {
        if let FindingDetail::ReadFailed {
            object:
                ReadFailureObject::Description {
                    name,
                    object_kind: ObjectKind::Query,
                },
            ..
        } = &finding.detail
        {
            let mut item = report(name, None);
            item.reasons
                .push(Issue::new(codes::SQL_QUERY_KIND, "descriptionAbsent"));
            reports.push(item);
        }
    }
    (result, reports)
}

fn report(name: &str, id: Option<QueryId>) -> QueryReport {
    QueryReport {
        name: name.to_owned(),
        id,
        kind: None,
        state: "refused",
        source: None,
        rows: 0,
        live: None,
        expanded_columns: None,
        reads_calculated_field: None,
        reasons: Vec::new(),
        order_by: Vec::new(),
        saved_order_by: Vec::new(),
    }
}

fn unsafe_name(name: &str) -> bool {
    bad_name(name) || name.ends_with(' ')
}

fn bind(
    ast: projection::Select<'_>,
    plan: &TablePlan<'_>,
    columns: &[super::super::Column],
    saved: Option<&str>,
    budget: &ReadBudget,
    report: &mut QueryReport,
) -> Result<Vec<usize>, Issue> {
    let fields = &plan.table.fields;
    let star = match ast.items.as_slice() {
        [Item::Star(table)] => Some(*table),
        items if items.iter().any(|item| matches!(item, Item::Star(_))) => {
            return Err(Issue::new(codes::SQL_QUERY_PROJECTION, "starMixed"));
        }
        _ => None,
    };
    let schema = || {
        Issue::new(
            codes::SQL_QUERY_SCHEMA,
            if star.is_some() {
                "starSchema"
            } else {
                "schema"
            },
        )
    };
    let limit = || Issue::syntax("bindingLimit");
    let resolve = |projection::Field(qualifier, name): projection::Field<'_>| {
        let unknown = || Issue::new(codes::SQL_QUERY_SCHEMA, "field").at_field(name);
        if unsafe_name(name) || qualifier.is_some_and(|table| !same(table, &plan.table.name)) {
            return Err(unknown());
        }
        budget.step(fields.len() as u64).map_err(|_| limit())?;
        let mut matches = fields
            .iter()
            .enumerate()
            .filter(|(_, f)| same(name, &f.name));
        let (i, _) = matches.next().ok_or_else(unknown)?;
        if matches.next().is_some() {
            Err(unknown())
        } else {
            Ok(i)
        }
    };
    let mut ordinals = Vec::new();
    let mut seen = BTreeSet::new();
    if let Some(qualifier) = star {
        if qualifier.is_some_and(|table| !same(table, &plan.table.name)) {
            return Err(Issue::new(codes::SQL_QUERY_SCHEMA, "starQualifier"));
        }
        // The bundle has checked the column limit. Use parent DDL order, not result order.
        budget.step(fields.len() as u64).map_err(|_| limit())?;
        for (i, field) in fields.iter().enumerate() {
            if field.in_row {
                if field.expression.is_some() {
                    return Err(
                        Issue::new(codes::SQL_QUERY_PROJECTION, "starCalculatedField")
                            .at_field(&field.name),
                    );
                }
                budget.record::<usize>().map_err(|_| limit())?;
                ordinals.push(i);
            } else {
                return Err(
                    Issue::new(codes::SQL_QUERY_PROJECTION, "starColumnNotCarried")
                        .at_field(&field.name),
                );
            }
        }
    } else {
        for item in ast.items {
            if let Item::Field(field) = item {
                ordinals.push(resolve(field)?);
            }
            if ordinals.len() > columns.len() {
                return Err(schema());
            }
        }
    }
    if ordinals.len() != columns.len() {
        return Err(schema());
    }
    let mut reads_calculated_field = false;
    for (&i, col) in ordinals.iter().zip(columns) {
        let field = &fields[i];
        if star.is_some() {
            budget.step(1).map_err(|_| limit())?;
            budget.charge_text(col.name.len()).map_err(|_| limit())?;
        }
        if !field.in_row
            || !matches!(
                field.value_type,
                Some(
                    ValueType::Integer
                        | ValueType::LongInteger
                        | ValueType::Currency
                        | ValueType::DateTime
                        | ValueType::Text
                        | ValueType::LongText
                )
            )
            || plan.kinds[i].is_none()
            || plan.kinds[i] != SqlType::for_field(field)
        {
            return Err(Issue::new(codes::SQL_QUERY_PROJECTION, "type").at_field(&field.name));
        }
        if unsafe_name(&col.name)
            || !seen.insert(name_key(&col.name))
            || col.name != field.name
            || Some(col.value_type) != field.value_type
            || col.type_code != field.type_code
            || col.scale.is_some()
        {
            return Err(schema().at_field(&field.name));
        }
        // A carried table has already admitted every calculation as bounded Short Text.
        reads_calculated_field |= plan.calculations[i].is_some();
    }
    let order = |sort: Vec<Order<'_>>, saved: bool| {
        let mut keys = Vec::new();
        for Order(field @ projection::Field(qualifier, name), descending) in sort {
            let i = if saved && qualifier.is_some_and(|q| same(q, &report.name)) {
                budget.step(ordinals.len() as u64).map_err(|_| limit())?;
                let mut matches = ordinals
                    .iter()
                    .copied()
                    .filter(|&i| same(name, &fields[i].name));
                let first = matches.next().filter(|_| matches.next().is_none());
                first.ok_or_else(|| Issue::new(codes::SQL_QUERY_SCHEMA, "field"))?
            } else {
                resolve(field)?
            };
            budget.step(ordinals.len() as u64).map_err(|_| limit())?;
            budget.record::<SortKey>().map_err(|_| limit())?;
            budget
                .charge_text(fields[i].name.len())
                .map_err(|_| limit())?;
            keys.push(SortKey {
                field: fields[i].name.clone(),
                descending,
                exposed: ordinals.contains(&i),
            });
        }
        Ok::<_, Issue>(keys)
    };
    report.order_by = order(ast.order, false)?;
    if !report.order_by.is_empty() {
        report
            .reasons
            .push(Issue::new(codes::SQL_QUERY_ORDER, "orderBy"));
    }
    if let Some(saved) = saved {
        let keys = projection::saved_order(budget, saved)
            .ok()
            .and_then(|keys| order(keys, true).ok());
        budget.check().map_err(|_| limit())?;
        if let Some(keys) = keys {
            report.saved_order_by = keys;
            report
                .reasons
                .push(Issue::new(codes::SQL_QUERY_ORDER, "savedOrderBy"));
        } else {
            report
                .reasons
                .push(Issue::new(codes::SQL_QUERY_ORDER, "savedOrderByUnresolved"));
        }
    }
    report.expanded_columns = star.map(|_| ordinals.len());
    report.reads_calculated_field = reads_calculated_field.then_some(true);
    Ok(ordinals)
}

#[cfg(test)]
mod tests;
