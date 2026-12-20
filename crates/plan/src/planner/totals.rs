//! Totals: each grand total a view shows, as the worksheet's query at a coarser grain.
//!
//! Tableau computes a grand total by aggregating the underlying rows again without the
//! totalled shelf's dimensions ("total using: automatic"), never by adding up the marks: an
//! average, a distinct count or a ratio of the total is not the sum of the marks'. The query
//! of a total is therefore the worksheet's own query without the grouping by those dimensions:
//! the same filters, the same measures (DAX measures, evaluated again at the coarser grain)
//! and the same row-existence rule. The rows total aggregates across the rows shelf's discrete
//! dimensions, the columns total across the columns shelf's, the corner across both; the
//! dimensions on the marks card still split it, as they split each pane.
//!
//! What the rule does not cover leaves the total out (`totals:<reason>`, never the
//! worksheet): a table calculation (Tableau's totals of one follow their own rules), a measure
//! filter, panes at different grains, a level-of-detail value, a field whose totals are not
//! automatic, Measure Names or a continuous field on the totalled shelf, a totalled dimension
//! the marks card also uses, a shelf with no discrete dimension, and subtotals.

use std::collections::BTreeSet;

use rfm_ir::NodeId;
use rfm_ir::plan::{
    Blocker, ColumnRef, DataPlan, InputTest, ModuleStatus, QueryModule, QueryPlan, QueryVariant,
    ResultSource, TotalKind, TotalPlan, WorksheetPlan,
};
use rfm_ir::semantic::{Place, SemanticModel, ViewRole, WorksheetSemantics};

use super::options::{Deviation, Experiments, PlanOptions};
use super::variants::plan_under;
use crate::blockers as b;
use crate::dax;
use crate::names::NameMap;

/// The totals `ws` shows, over its planned query `query`: the grand totals in the order rows,
/// columns, both, then the subtotals. Empty when the view shows none.
pub(super) fn plan(
    model: &SemanticModel,
    ws: &WorksheetSemantics,
    query: &QueryPlan,
) -> Vec<TotalPlan> {
    let mut kinds = Vec::new();
    if ws.grand_totals.rows {
        kinds.push(TotalKind::Rows);
    }
    if ws.grand_totals.columns {
        kinds.push(TotalKind::Columns);
    }
    if ws.grand_totals.rows && ws.grand_totals.columns {
        kinds.push(TotalKind::Both);
    }
    let mut out: Vec<TotalPlan> = kinds
        .into_iter()
        .map(|kind| match derive(model, ws, query, kind) {
            Ok((across, total)) => TotalPlan {
                kind,
                across,
                query: Some(total),
                blockers: Vec::new(),
                module: None,
            },
            Err(blockers) => TotalPlan {
                kind,
                across: Vec::new(),
                query: None,
                blockers,
                module: None,
            },
        })
        .collect();
    let subtotalled: Vec<NodeId> = ws
        .usages
        .iter()
        .filter(|u| u.place == Place::Subtotal)
        .filter_map(|u| u.field.instance.clone())
        .collect();
    if ws.usages.iter().any(|u| u.place == Place::Subtotal) {
        out.push(TotalPlan {
            kind: TotalKind::Subtotals,
            across: dedup(subtotalled),
            query: None,
            blockers: vec![
                b::TOTALS
                    .member("subtotals")
                    .at(None, "the subtotals: only grand totals have a rule"),
            ],
            module: None,
        });
    }
    out
}

/// The shelves a total aggregates across.
fn shelves(kind: TotalKind) -> &'static [Place] {
    match kind {
        TotalKind::Rows => &[Place::Rows],
        TotalKind::Columns => &[Place::Columns],
        TotalKind::Both => &[Place::Rows, Place::Columns],
        TotalKind::Subtotals => &[],
    }
}

/// The total `kind` of `ws` over its query `query` (planned in some state of its inputs): the
/// dimension instances it aggregates across, and its query; or what leaves it out.
///
/// # Errors
///
/// The blockers (`totals:<reason>`), sorted by construct.
pub(super) fn derive(
    model: &SemanticModel,
    ws: &WorksheetSemantics,
    query: &QueryPlan,
    kind: TotalKind,
) -> Result<(Vec<NodeId>, QueryPlan), Vec<Blocker>> {
    let mut blockers = Vec::new();
    let mut block = |member: &str, message: String| {
        blockers.push(b::TOTALS.member(member).at(None, message));
    };
    let name = kind_name(kind);
    let unordered;
    let query = if query.order_values.is_empty() {
        query
    } else {
        unordered = without_order_values(query);
        &unordered
    };
    if kind == TotalKind::Subtotals {
        block(
            "subtotals",
            format!("{name}: only grand totals have a rule"),
        );
    }
    if !query.table_calcs.is_empty() || !query.table_calc_filters.is_empty() {
        block(
            "tableCalc",
            format!("{name}: the view computes a table calculation"),
        );
    }
    if !query.measure_filters.is_empty() {
        block(
            "measureFilter",
            format!("{name}: the view filters on an aggregated value"),
        );
    }
    if !query.full_ranges.is_empty() {
        block(
            "fullRange",
            format!("{name}: a field of the view shows its full range"),
        );
    }
    if !query.padded_along.is_empty() {
        block(
            "padded",
            format!("{name}: Tableau pads the view's series along its axis"),
        );
    }
    if !query.grains.is_empty() {
        block(
            "panes",
            format!("{name}: the panes of the view have different grains"),
        );
    }
    if !query.lods.is_empty() {
        block(
            "lod",
            format!("{name}: a measure uses a level-of-detail value"),
        );
    }
    for column in &query.result {
        let instances: Vec<&NodeId> = match &column.source {
            ResultSource::Measure { .. } | ResultSource::TableCalc { .. } => vec![&column.instance],
            ResultSource::MeasureValues { members } => {
                members.iter().map(|m| &m.instance).collect()
            }
            _ => Vec::new(),
        };
        for instance in instances {
            if let Some(using) = total_using(model, instance) {
                block(
                    "totalUsing",
                    format!(
                        "{name}: a measure's totals are computed using {using}, not automatically"
                    ),
                );
            }
        }
    }
    let places = shelves(kind);
    let mut across: Vec<NodeId> = Vec::new();
    let mut removed: BTreeSet<&ColumnRef> = BTreeSet::new();
    for usage in ws.usages.iter().filter(|u| places.contains(&u.place)) {
        let Some(id) = &usage.field.instance else {
            block(
                "unresolved",
                format!("{name}: a field on the totalled shelf does not resolve"),
            );
            continue;
        };
        let column = query.result.iter().find(|c| &c.instance == id);
        match column.map(|c| &c.source) {
            Some(ResultSource::GroupBy { column }) => {
                if model.instance(id).and_then(|i| i.continuous) == Some(true) {
                    block(
                        "continuous",
                        format!("{name}: a continuous field is on the totalled shelf"),
                    );
                } else if ws.usages.iter().any(|u| {
                    u.field.instance.as_ref() == Some(id)
                        && matches!(u.place, Place::Encoding { .. })
                }) {
                    block(
                        "markedDimension",
                        format!("{name}: a totalled dimension is also on the marks card"),
                    );
                } else if !across.contains(id) {
                    across.push(id.clone());
                    removed.insert(column);
                }
            }
            Some(ResultSource::MeasureNames) => block(
                "measureNames",
                format!("{name}: Measure Names is on the totalled shelf"),
            ),
            Some(
                ResultSource::Measure { .. }
                | ResultSource::TableCalc { .. }
                | ResultSource::MeasureValues { .. }
                | ResultSource::Parameter { .. }
                | ResultSource::Grain,
            ) => {}
            None => {
                let measure = model
                    .instance(id)
                    .is_some_and(|i| i.role == ViewRole::Measure);
                if !measure {
                    block(
                        "unresolved",
                        format!("{name}: a field on the totalled shelf has no column in the query"),
                    );
                }
            }
        }
    }
    // Another instance grouped by a totalled column would lose its grouping too.
    if query.result.iter().any(|c| {
        matches!(&c.source, ResultSource::GroupBy { column } if removed.contains(column))
            && !across.contains(&c.instance)
    }) {
        block(
            "markedDimension",
            format!("{name}: a totalled dimension's column also groups another field of the view"),
        );
    }
    let shelf_has_dimension = |place: &Place| {
        ws.usages.iter().filter(|u| &u.place == place).any(|u| {
            u.field.instance.as_ref().is_some_and(|id| {
                query.result.iter().any(|c| {
                    &c.instance == id
                        && matches!(
                            c.source,
                            ResultSource::GroupBy { .. } | ResultSource::MeasureNames
                        )
                })
            })
        })
    };
    if kind != TotalKind::Subtotals && !places.iter().all(shelf_has_dimension) {
        block(
            "noDimension",
            format!("{name}: the totalled shelf has no discrete dimension"),
        );
    }
    if !blockers.is_empty() {
        blockers.sort_by(|a, b| a.construct.cmp(&b.construct));
        blockers.dedup_by(|a, b| a.construct == b.construct);
        return Err(blockers);
    }
    let mut total = query.clone();
    total.group_by.retain(|c| !removed.contains(c));
    total
        .computed_dimensions
        .retain(|d| !removed.contains(&d.column));
    total.result.retain(|c| !across.contains(&c.instance));
    Ok((across, total))
}

/// `query` without the values that order its headers' members: a total has no member to
/// order, and their totals of a table calculation are not the view's.
fn without_order_values(query: &QueryPlan) -> QueryPlan {
    let mut out = query.clone();
    let order: BTreeSet<&NodeId> = query.order_values.iter().map(|o| &o.instance).collect();
    out.measures.retain(|m| !order.contains(&m.instance));
    out.lods.retain(|l| !order.contains(&l.calc));
    out.result.retain(|c| !order.contains(&c.instance));
    out.order_values.clear();
    out
}

/// How the totals of the measure instance `id` aggregate it, when not automatically: as the
/// instance says, or else its base field.
fn total_using(model: &SemanticModel, id: &NodeId) -> Option<String> {
    let instance = model.instance(id)?;
    if let Some(using) = &instance.total_using {
        return Some(using.clone());
    }
    let field = model.field(instance.field.as_ref()?)?;
    model
        .datasources
        .iter()
        .find(|d| d.name == field.datasource)?
        .field_total_using
        .get(&field.name)
        .cloned()
}

fn kind_name(kind: TotalKind) -> &'static str {
    match kind {
        TotalKind::Rows => "the grand total of the rows",
        TotalKind::Columns => "the grand total of the columns",
        TotalKind::Both => "the grand total of rows and columns",
        TotalKind::Subtotals => "the subtotals",
    }
}

fn dedup(ids: Vec<NodeId>) -> Vec<NodeId> {
    let mut out: Vec<NodeId> = Vec::new();
    for id in ids {
        if !out.contains(&id) {
            out.push(id);
        }
    }
    out
}

/// The module of each total of `plan` that has a query: variant for variant of the
/// worksheet's module, the total of the query each served variant serves (the saved query for
/// the first, `queries` for the others, by index), unserved where the worksheet's variant is or
/// where the total is left out in its states. Nothing when the worksheet has no module.
pub(super) fn add_modules(
    model: &SemanticModel,
    ws: &WorksheetSemantics,
    plan: &mut WorksheetPlan,
    queries: &[(usize, QueryPlan)],
    deviation: Option<Deviation>,
) {
    let (Some(module), Some(saved)) = (&plan.module, &plan.query) else {
        return;
    };
    let keeps_last = deviation == Some(Deviation::NothingTickedKeepsLast);
    let empty_case = |v: &QueryVariant| {
        v.when().iter().any(|c| {
            c.tests
                .iter()
                .any(|t| matches!(t, InputTest::IsEmpty { outcome: true, .. }))
        })
    };
    let saved_index = usize::from(module.variants.first().is_some_and(empty_case));
    for total in &mut plan.totals {
        if total.query.is_none() {
            continue;
        }
        let variants: Vec<QueryVariant> = module
            .variants
            .iter()
            .enumerate()
            .map(|(i, v)| {
                let QueryVariant::Served { when, .. } = v else {
                    return v.clone();
                };
                let unserved = |constructs: Vec<String>| {
                    debug_assert!(!constructs.is_empty(), "an unserved total names nothing");
                    QueryVariant::Unserved {
                        when: when.clone(),
                        constructs,
                    }
                };
                let constant = keeps_last && empty_case(v);
                let query = if i == saved_index || constant {
                    Some(saved)
                } else {
                    queries.iter().find(|(v, _)| *v == i).map(|(_, q)| q)
                };
                let Some(query) = query else {
                    return unserved(vec![b::TOTALS.member("variant").name().to_owned()]);
                };
                match derive(model, ws, query, total.kind) {
                    Ok((_, q)) => match dax::query_template_with(&q, deviation).and_then(
                        |(template, values)| {
                            if let Some((input, _)) = q
                                .measure_names
                                .as_ref()
                                .and_then(|f| f.wiring.input())
                                .filter(|_| constant)
                                && let Some(value) = values.get(&input.id)
                            {
                                let state =
                                    [(input.id.clone(), value.clone())].into_iter().collect();
                                crate::template::specialise_template(&template, &state)
                            } else {
                                Ok(template)
                            }
                        },
                    ) {
                        Ok(template) => QueryVariant::Served {
                            when: when.clone(),
                            template,
                            result: q.result,
                        },
                        Err(_) => unserved(vec![b::DAX.member("emit").name().to_owned()]),
                    },
                    Err(blockers) => {
                        let mut constructs: Vec<String> =
                            blockers.into_iter().map(|b| b.construct).collect();
                        constructs.dedup();
                        unserved(constructs)
                    }
                }
            })
            .collect();
        let status = if variants
            .iter()
            .any(|v| matches!(v, QueryVariant::Unserved { .. }))
        {
            ModuleStatus::Partial
        } else {
            ModuleStatus::Complete
        };
        total.module = Some(QueryModule {
            status,
            inputs: module.inputs.clone(),
            variants,
        });
    }
}

/// What leaves a total of a worksheet out, as one line: for diagnostics.
pub(super) fn left_out(plan: &WorksheetPlan) -> Vec<(TotalKind, &Blocker)> {
    plan.totals
        .iter()
        .flat_map(|t| t.blockers.iter().map(move |b| (t.kind, b)))
        .collect()
}

/// The query of the total `kind` of `worksheet` (of `plan`) planned in `model`'s state, as
/// the planner makes it: the worksheet's own query in the state ([`plan_under`]) at the
/// total's grain. `Ok(None)` when the worksheet does not plan in the state.
///
/// # Errors
///
/// When the total is left out in the state: its blockers' constructs.
pub fn total_under(
    model: &SemanticModel,
    names: &NameMap,
    rules: (&PlanOptions, &Experiments),
    plan: &DataPlan,
    worksheet: &NodeId,
    kind: TotalKind,
) -> Result<Option<QueryPlan>, Vec<String>> {
    let (options, experiments) = rules;
    let query =
        plan_under(model, names, options, experiments, plan, worksheet).and_then(|p| p.query);
    total_of(model, worksheet, query.as_ref(), kind)
}

/// [`total_under`] given the worksheet's own query in the state (`None` when it does not plan
/// there), for a caller that has replanned it against designs it restored once.
pub(crate) fn total_of(
    model: &SemanticModel,
    worksheet: &NodeId,
    query: Option<&QueryPlan>,
    kind: TotalKind,
) -> Result<Option<QueryPlan>, Vec<String>> {
    let (Some(ws), Some(query)) = (model.worksheets.iter().find(|w| &w.id == worksheet), query)
    else {
        return Ok(None);
    };
    derive(model, ws, query, kind)
        .map(|(_, q)| Some(q))
        .map_err(|blockers| blockers.into_iter().map(|b| b.construct).collect())
}
