use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::{fs, path::Path};

use rfm_ir::DiagnosticCode;
use serde::Serialize;

use crate::statement::projection::{self, FirstPass, Item, Order};
use crate::{codes, inventory::ExternalSource};

use super::super::{
    Bundle, FindingDetail, ObjectId, ObjectKind, Query, QueryId, QueryKind, QueryNotRunReason,
    ReadBudget, ReadFailureObject, TableId, ValueType,
};
use super::{
    SqlType, is_zero,
    plan::{TablePlan, bad_name, name_key},
    query_proof::{self, PreflightFailure},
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
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub columns: Vec<SourceColumn>,
    #[serde(skip_serializing_if = "Option::is_none")]
    proof: Option<&'static str>,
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
        self.columns.clear();
        self.proof = None;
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
pub(super) struct SourceColumn {
    table: TableId,
    field: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    alias: Option<String>,
}

#[derive(Debug, Serialize)]
struct SortKey {
    #[serde(skip_serializing_if = "Option::is_none")]
    table: Option<TableId>,
    field: String,
    descending: bool,
    exposed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    alias: Option<String>,
}

pub(super) struct View<'a> {
    pub query: &'a Query,
    pub table: TableId,
    pub fields: Vec<usize>,
    pub join: Option<Join>,
}

pub(super) struct Join {
    pub tables: Vec<TableId>,
    pub edges: Vec<[(usize, usize); 2]>,
    pub slots: Vec<(usize, usize)>,
    pub extended: bool,
    pub count_mismatch: bool,
    pub reservation: Option<query_proof::Reservation>,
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

#[cfg(test)]
pub(super) fn admit<'a>(
    bundle: &'a Bundle,
    plans: &BTreeMap<TableId, TablePlan<'a>>,
    budget: &ReadBudget,
) -> Admission<'a> {
    admit_at(bundle, plans, budget, Path::new(""))
}

pub(super) fn admit_at<'a>(
    bundle: &'a Bundle,
    plans: &BTreeMap<TableId, TablePlan<'a>>,
    budget: &ReadBudget,
    spool: &Path,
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
    let mut memory = 0;
    let mut deferred: VecDeque<(&Query, &'static str, usize)> = VecDeque::new();
    let extra = ReadBudget::new(16 << 20, 16 << 20);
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
    let mut incoming = oracle.queries.iter();
    while let Some((q, parsed, index)) = incoming
        .next()
        .map(|q| (q, projection::parse_first(budget, &q.sql), None))
        .or_else(|| {
            deferred.pop_front().map(|(q, why, index)| {
                let parsed = projection::parse_extension(&extra, &q.sql, why);
                (q, parsed.map(FirstPass::Select), Some(index))
            })
        })
    {
        if let Ok(FirstPass::Extend(why)) = parsed {
            deferred.push_back((q, why, reports.len()));
            reports.push(report(&q.name, Some(q.id)));
            continue;
        }
        let budget = if index.is_some() { &extra } else { budget };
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
        match parsed {
            Ok(FirstPass::Select(ast)) => {
                let source = |table: &str| match sources.get(&name_key(table)) {
                    None => Err("sourceAbsent"),
                    Some(None) => Err("sourceAmbiguous"),
                    Some(Some((name, _)))
                        if !same(table, name)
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
                let mut checked = |table| {
                    source(table)
                        .inspect_err(|&cause| {
                            let mut issue = Issue::new(codes::SQL_QUERY_SOURCE, cause);
                            issue.source = (!unsafe_name(table)).then(|| table.to_owned());
                            report.reasons.push(issue);
                        })
                        .ok()
                };
                let names = ast
                    .join
                    .as_ref()
                    .map_or_else(|| std::slice::from_ref(&ast.table), |j| j.tables.as_slice());
                let plans: Vec<_> = names.iter().map(|&name| checked(name)).collect();
                if let (Some(plans), Some(schema)) =
                    (plans.into_iter().collect::<Option<Vec<_>>>(), &q.result)
                {
                    let plan = plans[0];
                    let saved = part.and_then(|p| p.saved_sort.as_deref());
                    match if ast.join.is_some() {
                        bind_join(
                            ast,
                            &plans,
                            schema,
                            saved,
                            budget,
                            &mut report,
                            (spool, &mut memory),
                        )
                        .map(|join| (Vec::new(), Some(join)))
                    } else {
                        bind(ast, plan, &schema.columns, saved, budget, &mut report)
                            .map(|fields| (fields, None))
                    } {
                        Ok((fields, join))
                            if report
                                .reasons
                                .iter()
                                .all(|r| r.code == codes::SQL_QUERY_ORDER) =>
                        {
                            report.source = join.is_none().then_some(plan.table.id);
                            report.rows = schema.count;
                            result.insert(
                                q.id,
                                View {
                                    query: q,
                                    table: plan.table.id,
                                    fields,
                                    join,
                                },
                            );
                        }
                        Ok(_) => {}
                        Err(reason) => report.reasons.push(reason),
                    }
                }
            }
            Err(reason) if q.kind == Some(QueryKind::Select) => {
                report.reasons.push(Issue::syntax(reason))
            }
            Ok(FirstPass::Extend(_)) | Err(_) => {}
        }
        if !result.contains_key(&q.id) {
            report.clear_projection();
        }
        let mut distinct = BTreeSet::new();
        report
            .reasons
            .retain(|r| distinct.insert((r.code.clone(), r.cause, r.source.clone())));
        if let Some(i) = index {
            reports[i] = report;
        } else {
            reports.push(report);
        }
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

fn extended(ast: &projection::Select<'_>) -> bool {
    ast.join.as_ref().is_some_and(|j| j.tables.len() > 2)
        || ast.items.iter().any(|i| matches!(i, Item::Alias(..)))
}

fn report(name: &str, id: Option<QueryId>) -> QueryReport {
    QueryReport {
        name: name.to_owned(),
        id,
        kind: None,
        state: "refused",
        source: None,
        columns: Vec::new(),
        proof: None,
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

fn projection_type(plan: &TablePlan<'_>, i: usize) -> bool {
    use ValueType::{Currency, DateTime, Integer, LongInteger, LongText, Text};
    let field = &plan.table.fields[i];
    field.in_row
        && matches!(
            field.value_type,
            Some(Integer | LongInteger | Currency | DateTime | Text | LongText)
        )
        && plan.kinds[i].is_some()
        && plan.kinds[i] == SqlType::for_field(field)
}

fn bind_join(
    ast: projection::Select<'_>,
    plans: &[&TablePlan<'_>],
    result: &super::super::QueryResult,
    saved: Option<&str>,
    budget: &ReadBudget,
    report: &mut QueryReport,
    (spool, memory): (&Path, &mut u64),
) -> Result<Join, Issue> {
    let columns = &result.columns;
    let extended = extended(&ast);
    if plans
        .iter()
        .map(|p| p.table.id)
        .collect::<BTreeSet<_>>()
        .len()
        != plans.len()
    {
        return Err(Issue::syntax("joinSelf"));
    }
    let schema = |why| Issue::new(codes::SQL_QUERY_SCHEMA, why);
    let projection = |why| Issue::new(codes::SQL_QUERY_PROJECTION, why);
    let limit = |_| Issue::syntax("bindingLimit");
    let field = |(s, i): (usize, usize)| &plans[s].table.fields[i];
    let same_table = |s: usize, name: &str| same(name, &plans[s].table.name);
    let aliases: BTreeSet<_> = ast
        .items
        .iter()
        .filter_map(|i| match i {
            Item::Alias(_, name) => Some(name_key(name)),
            _ => None,
        })
        .collect();
    let resolve = |projection::Field(qualifier, name): projection::Field<'_>, key| {
        budget
            .step(plans.iter().map(|plan| plan.kinds.len() as u64).sum())
            .map_err(limit)?;
        let mut found = plans
            .iter()
            .enumerate()
            .filter(|(s, _)| qualifier.is_none_or(|q| same_table(*s, q)))
            .flat_map(|(s, p)| {
                p.table
                    .fields
                    .iter()
                    .enumerate()
                    .filter(move |(_, f)| same(name, &f.name))
                    .map(move |(i, _)| (s, i))
            });
        found
            .next()
            .filter(|_| {
                found.next().is_none()
                    && !unsafe_name(name)
                    && (key || qualifier.is_some() || !aliases.contains(&name_key(name)))
            })
            .ok_or_else(|| {
                if key {
                    Issue::syntax("joinPredicate")
                } else {
                    schema("field").at_field(name)
                }
            })
    };
    let predicate = || Issue::syntax("joinPredicate");
    let mut pending = ast
        .join
        .ok_or_else(predicate)?
        .edges
        .into_iter()
        .map(|[a, b]| Ok([resolve(a, true)?, resolve(b, true)?]))
        .collect::<Result<Vec<_>, Issue>>()?;
    let mut edges = Vec::new();
    let mut seen_sources = BTreeSet::from([0]);
    while !pending.is_empty() {
        let next = pending
            .iter()
            .position(|[a, b]| seen_sources.contains(&a.0) != seen_sources.contains(&b.0))
            .ok_or_else(predicate)?;
        let [a, b] = pending.remove(next);
        let edge = if seen_sources.contains(&a.0) {
            [a, b]
        } else {
            [b, a]
        };
        for (s, i) in edge {
            if !matches!(plans[s].kinds[i], Some(SqlType::Int | SqlType::Identity))
                || !field((s, i)).in_row
                || field((s, i)).expression.is_some()
            {
                return Err(projection("joinKeyType")
                    .at_source(&plans[s].table.name)
                    .at_field(&field((s, i)).name));
            }
        }
        seen_sources.insert(edge[1].0);
        edges.push(edge);
    }
    let mut slots = Vec::new();
    let mut labels = Vec::new();
    let mut expanded = None;
    for item in ast.items {
        match item {
            Item::Field(f) => {
                slots.push(resolve(f, false)?);
                labels.push(None);
            }
            Item::Alias(f, alias) => {
                slots.push(resolve(f, false)?);
                labels.push(Some(alias));
            }
            Item::Star(q) => {
                let q = q.ok_or_else(|| projection("starMixed"))?;
                let s = (0..plans.len())
                    .find(|&s| same_table(s, q))
                    .ok_or_else(|| schema("starQualifier"))?;
                budget.step(plans[s].kinds.len() as u64).map_err(limit)?;
                for (i, f) in plans[s].table.fields.iter().enumerate() {
                    if !f.in_row {
                        return Err(projection("starColumnNotCarried").at_field(&f.name));
                    }
                    if f.expression.is_some() {
                        return Err(projection("starCalculatedField").at_field(&f.name));
                    }
                    slots.push((s, i));
                    labels.push(None);
                    *expanded.get_or_insert(0) += 1;
                }
            }
        }
        if slots.len() > columns.len() || slots.len() > 255 {
            return Err(schema("joinSchema"));
        }
    }
    let mut seen = BTreeSet::new();
    if slots.len() != columns.len() {
        return Err(schema("joinSchema"));
    }
    for ((&(s, i), col), alias) in slots.iter().zip(columns).zip(&labels) {
        let f = field((s, i));
        budget.record::<SourceColumn>().map_err(limit)?;
        budget.charge_text(f.name.len()).map_err(limit)?;
        if let Some(alias) = alias {
            budget.charge_text(alias.len()).map_err(limit)?;
        }
        if !projection_type(plans[s], i) {
            return Err(projection("type").at_field(&f.name));
        }
        if alias.unwrap_or(&f.name) != col.name
            || unsafe_name(&col.name)
            || !seen.insert(name_key(&col.name))
            || f.value_type != Some(col.value_type)
            || f.type_code != col.type_code
            || col.scale.is_some()
        {
            return Err(schema("joinSchema").at_field(&f.name));
        }
    }
    let sort = |keys: Vec<Order<'_>>, is_saved: bool| {
        keys.into_iter()
            .map(|Order(f, descending)| {
                let (s, i, alias) = if is_saved {
                    let projection::Field(q, name) = f;
                    budget.step(slots.len() as u64).map_err(limit)?;
                    slots
                        .iter()
                        .copied()
                        .zip(labels.iter().copied())
                        .find(|&((s, i), alias)| {
                            alias.unwrap_or(&field((s, i)).name) == name
                                && q.is_none_or(|q| {
                                    same(q, &report.name) || (alias.is_none() && same_table(s, q))
                                })
                        })
                        .map(|((s, i), alias)| (s, i, alias))
                        .ok_or_else(|| schema("field"))?
                } else {
                    let (s, i) = resolve(f, false)?;
                    (s, i, None)
                };
                budget.step(slots.len() as u64).map_err(limit)?;
                budget.record::<SortKey>().map_err(limit)?;
                let name = &field((s, i)).name;
                budget.charge_text(name.len()).map_err(limit)?;
                Ok(SortKey {
                    table: Some(plans[s].table.id),
                    field: name.clone(),
                    descending,
                    exposed: slots.contains(&(s, i)),
                    alias: alias.map(str::to_owned),
                })
            })
            .collect::<Result<Vec<_>, Issue>>()
    };
    report.order_by = sort(ast.order, false)?;
    if !report.order_by.is_empty() {
        report
            .reasons
            .push(Issue::new(codes::SQL_QUERY_ORDER, "orderBy"));
    }
    if let Some(saved) = saved {
        let keys = projection::saved_order(budget, saved)
            .ok()
            .and_then(|s| sort(s, true).ok());
        budget.check().map_err(limit)?;
        let cause = keys
            .as_ref()
            .map_or("savedOrderByUnresolved", |_| "savedOrderBy");
        report.saved_order_by = keys.unwrap_or_default();
        report
            .reasons
            .push(Issue::new(codes::SQL_QUERY_ORDER, cause));
    }
    let too_large = || Issue::syntax("joinLimit");
    let mut join = Join {
        tables: plans.iter().map(|p| p.table.id).collect(),
        edges,
        slots,
        extended,
        count_mismatch: false,
        reservation: None,
    };
    let retained = if extended {
        if report
            .reasons
            .iter()
            .any(|r| r.code != codes::SQL_QUERY_ORDER)
        {
            return Ok(join);
        }
        let (retained, cap) = query_proof::preflight(&join, plans, spool, result.count, budget)
            .map_err(|failure| match failure {
                PreflightFailure::Limit => too_large(),
                PreflightFailure::Unreadable => {
                    Issue::new(codes::SQL_QUERY_PROOF, "queryProofUnreadable")
                }
            })?;
        join.count_mismatch = cap.is_none();
        join.reservation = cap;
        retained
    } else {
        let [l, r] = [0, 1].map(|s| plans[s].table.rows.as_ref().map_or(0, |r| r.count));
        let bytes = |s: usize, n| {
            if n == 0 {
                Ok(0)
            } else {
                fs::metadata(spool.join(plans[s].table.id.to_string()))
                    .map(|m| m.len())
                    .map_err(|_| too_large())
            }
        };
        let (lb, rb) = (bytes(0, l)?, bytes(1, r)?);
        let pairs = l.saturating_mul(r);
        if pairs > 4096 || l.saturating_add(r) > 512 {
            return Err(too_large());
        }
        join.count_mismatch = result.count > pairs;
        let work = lb
            .saturating_mul(r.max(1))
            .saturating_add(rb.saturating_mul(l.max(1)))
            .saturating_add(pairs.saturating_mul(32 * join.slots.len() as u64));
        let cells = |p: &TablePlan<'_>, n| {
            n * p
                .table
                .fields
                .iter()
                .map(|f| 32 + 2 * u64::from(f.size) * u64::from(f.expression.is_some()))
                .sum::<u64>()
        };
        let retained = 2_u64
            .saturating_mul(lb.saturating_add(rb))
            .saturating_add(cells(plans[0], l) + cells(plans[1], r) + 384 * pairs);
        if work > 4 << 20 {
            return Err(too_large());
        }
        retained
    };
    if memory.saturating_add(retained) > 16 << 20 {
        return Err(too_large());
    }
    if report
        .reasons
        .iter()
        .all(|r| r.code == codes::SQL_QUERY_ORDER)
    {
        *memory += retained;
    }
    report.proof = Some("offlineJoinEvaluation");
    report.expanded_columns = expanded;
    report.reads_calculated_field = join
        .slots
        .iter()
        .any(|&(s, i)| plans[s].calculations[i].is_some())
        .then_some(true);
    report.columns = join
        .slots
        .iter()
        .zip(labels)
        .map(|(&(s, i), alias)| SourceColumn {
            table: plans[s].table.id,
            field: field((s, i)).name.clone(),
            alias: alias.map(str::to_owned),
        })
        .collect();
    Ok(join)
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
        if !projection_type(plan, i) {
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
                table: None,
                field: fields[i].name.clone(),
                descending,
                exposed: ordinals.contains(&i),
                alias: None,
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
