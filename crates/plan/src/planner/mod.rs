//! The planner: physical designs and per-worksheet query plans.
//!
//! The rules follow the order of operations of the architecture document (section 6):
//!
//! - Every value the data alone determines is a model column: copies of staged columns, date
//!   parts and truncations, static row-level calculations, and static FIXED level-of-detail
//!   values as window aggregates over their dimensions, computed over all rows, so before any
//!   dimension filter.
//! - A level-of-detail value lives at its own grain. An aggregate of it in the view iterates
//!   the distinct combinations of the combined grain (its dimensions together with the view's)
//!   within each view cell; [`LodValue::iterate`] holds the part outside the view's grain.
//! - INCLUDE and EXCLUDE are computed in the query, after the dimension filters (stage 4). An
//!   EXCLUDE removes the grouping of the excluded columns, not their filters: the stage-4
//!   filters on them are applied again.
//! - A group of the view exists when at least one row passes the filters, whatever its
//!   measures.
//!
//! Each worksheet is planned against a copy of its data source's design; the copy is kept only
//! when the worksheet plans completely, so the model holds only what planned worksheets use.
//!
//! | Module | Owns |
//! |---|---|
//! | this one | [`plan`]: every visible worksheet, in id order, and the designs they keep |
//! | `options` | [`PlanOptions`] and the deliberate violations ([`Deviation`]) |
//! | `params` | a parameter's value in a design column (a column per value); what each parameter changes |
//! | `param_aggregates` | a parameter inside a measure's aggregate, computed in the query |
//! | `param_dimensions` | a dimension over a parameter with many values, computed in the query |
//! | `param_filters` | filters on a parameter condition |
//! | `worksheet` | one worksheet: binding to a staged table, the phases in order, trial emission |
//! | `design` | the physical design: copied and derived model columns and their names |
//! | `grain` | the view's grain: panes, dimensions, the column of each dimension instance |
//! | `filters` | filters: one rule per scope, stage and kind; filter members as literals |
//! | `controls` | filter controls: what each lists, and the query that lists it (its domain) |
//! | `opening` | the query of the value a parameter opens on, when Tableau reads it from a field |
//! | `measures` | measures: aggregation of a field, user aggregates, measure names |
//! | `table_calcs` | table calculations on a measure: addressing, ordering, the running sum |
//! | `totals` | grand totals: the worksheet's query without the totalled shelf's grouping |
//! | `lod` | level-of-detail values: placement, dynamic FIXED, columns for row-level parts |
//! | `result` | result columns: names, and their mapping to Tableau's column instances |
//! | `sort_measures` | a measure the view is sorted by and does not show: whether Tableau lists it (rule S1), and its result column |
//! | `variants` | the query module: one template per distinct query over the states of the inputs |
//! | `fusion` | one query for several worksheets of a dashboard, and taking one out ([`unfuse`]) |
//! | `engines` | the check that each engine has a verified form for what it is given |
//! | `bounds` | bounds from staging's counts; forms blocked above the size they are measured at |
//! | `collation` | text whose values differ only in case, where an engine compares unlike Tableau |
//! | `diagnostics` | one diagnostic per blocker, and one per worksheet |
//! | `finishing` | finishing columns and each blocked worksheet's hand-off, added to the finished plan |
//!
//! Blockers are raised through the registry ([`crate::blockers`]).
//!
//! [`LodValue::iterate`]: rfm_ir::plan::LodValue::iterate

mod actions;
mod bounds;
mod collation;
mod conditions;
mod controls;
mod design;
mod diagnostics;
mod domain_modules;
mod engines;
mod filters;
mod finishing;
mod fused_modules;
mod fusion;
mod geocode;
mod grain;
mod guard;
mod lod;
mod makepoint;
mod measures;
mod naming;
mod opening;
mod options;
mod order_values;
mod param_aggregates;
mod param_dimensions;
mod param_filters;
mod param_shown;
mod params;
mod relationships;
mod relative_date;
mod result;
mod sort_measures;
mod table_calcs;
mod time_grid;
mod totals;
mod variants;
mod worksheet;

use std::collections::BTreeMap;

use rfm_ir::plan::{DataPlan, OpeningQuery, PhysicalDesign, QueryPlan, WorksheetPlan};
use rfm_ir::semantic::{SemanticModel, WorksheetSemantics};
use rfm_ir::{Diagnostics, NodeId};

use crate::blockers;
use crate::expr::Fold;
use crate::names::NameMap;
use design::Design;
use diagnostics::{report, report_unserved_action};
use result::name_collision;
use worksheet::{Designs, plan_worksheet};

pub use actions::with_action_filters;
pub use actions::{UNSERVED_ACTION_INPUT, is_unserved_action_input, unserved_action_input};
pub(crate) use actions::{action_input, clearing_keeps, stale_action_filter, written_keeps};
pub(crate) use filters::unescape_member;
pub(crate) use filters::{
    FilterInputs, could_set, filter_input, kind_keeps, member_literal, state_kind,
};
pub use filters::{NoFilterInput, no_filter_input};
pub use finishing::add_jointly as add_finishing_jointly;
pub use fused_modules::{FusedUnder, fused_under};
pub use fusion::unfuse;
pub use measures::{Driver, measure_names_driver};
pub use options::{
    Clock, Deviation, Experiments, FinishingColumns, GroupingLimits, PlanOptions, Zone,
};
pub use relationships::{KeyValues, RelationshipKeyValues, relationship_key_values};
pub(crate) use totals::total_of;
pub use totals::total_under;
pub(crate) use variants::{Replanner, unserved_constructs};
pub use variants::{parameter_input, plan_under};

/// The name of the helper output column that carries the row-existence rule.
const ROWS_COLUMN: &str = "@rows";

/// The planner's output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Planning {
    /// The plan.
    pub plan: DataPlan,
    /// One diagnostic per blocker, and one per worksheet saying whether it was planned.
    pub diagnostics: Diagnostics,
    deviation: Option<Deviation>,
}

impl Planning {
    /// The deliberate violation to apply when emitting the plan.
    #[must_use]
    pub const fn deviation(&self) -> Option<Deviation> {
        self.deviation
    }
}

/// Plans every visible worksheet of `model` against the staged names, with each planned
/// worksheet's query module.
#[must_use]
pub fn plan(model: &SemanticModel, names: &NameMap, options: &PlanOptions) -> Planning {
    plan_with(model, names, options, &Experiments::default())
}

/// [`plan`], with rules not yet proven against Tableau turned on ([`Experiments`]).
#[must_use]
pub fn plan_with(
    model: &SemanticModel,
    names: &NameMap,
    options: &PlanOptions,
    experiments: &Experiments,
) -> Planning {
    plan_all(model, names, options, experiments, true)
}

/// [`plan_with`] without query modules: every worksheet's plan exactly as [`plan_with`] makes
/// it, but for [`rfm_ir::plan::WorksheetPlan::module`] and each control's domain module
/// ([`rfm_ir::plan::ControlPlan::module`]), and the designs of the saved states alone. For
/// checking that modules change nothing else.
#[must_use]
pub fn plan_without_modules(
    model: &SemanticModel,
    names: &NameMap,
    options: &PlanOptions,
    experiments: &Experiments,
) -> Planning {
    plan_all(model, names, options, experiments, false)
}

fn plan_all(
    model: &SemanticModel,
    names: &NameMap,
    options: &PlanOptions,
    experiments: &Experiments,
    modules: bool,
) -> Planning {
    naming::Scope::current_or_new()
        .enter(|| plan_scoped(model, names, options, experiments, modules))
}

/// Runs `f` with the names of derived columns decided once for one workbook's model: a plan
/// made in `f` ([`plan_with`]) and every check of it made there (the conformance of its
/// modules, fused queries and requests) share what deciding a name lowered, instead of each
/// lowering the model's fields again. The names are the same either way; `f` must plan one
/// model (in any of its states), not two workbooks.
pub fn sharing_names<R>(f: impl FnOnce() -> R) -> R {
    naming::Scope::default().enter(f)
}

fn plan_scoped(
    model: &SemanticModel,
    names: &NameMap,
    options: &PlanOptions,
    experiments: &Experiments,
    modules: bool,
) -> Planning {
    let saved_model = model;
    let augmented = actions::with_action_filters(model);
    let model: &SemanticModel = &augmented;
    let mut sheets: Vec<&WorksheetSemantics> = model
        .worksheets
        .iter()
        .filter(|w| w.visibility.visible)
        .collect();
    sheets.sort_by(|a, b| a.id.cmp(&b.id));
    // Openings that do not plan block their readers before any keeps a design.
    let unopened = opening::trial(model, names, options, experiments);
    let draft = naming::LookupNames::Collect
        .enter(|| plan_saved(model, names, (options, experiments), &sheets, &unopened));
    let reserved = lookup_reservations(&draft);
    let replay = !reserved.is_empty();
    naming::LookupNames::reserved(reserved).enter(|| {
        let planned = if replay {
            plan_saved(model, names, (options, experiments), &sheets, &unopened)
        } else {
            draft
        };
        finish_plan(
            (model, saved_model),
            names,
            (options, experiments),
            &sheets,
            modules,
            planned,
            unopened,
        )
    })
}

struct SavedPlan {
    designs: Designs,
    worksheets: Vec<WorksheetPlan>,
    saved: Vec<Saved>,
}

fn lookup_reservations(draft: &SavedPlan) -> BTreeMap<(String, String), naming::ReservedNames> {
    draft
        .designs
        .iter()
        .filter(|(_, d)| !d.lookups.is_empty())
        .map(|(key, design)| {
            let mut ordinary = design.clone();
            ordinary
                .columns
                .retain(|c| !c.name.starts_with("__rfm_lookup_draft"));
            let mut names: naming::ReservedNames = draft
                .worksheets
                .iter()
                .filter(|w| w.datasource.as_deref() == Some(design.datasource.as_str()))
                .filter_map(|w| w.query.as_ref())
                .filter(|q| q.table == design.table && name_collision(q, &ordinary).is_none())
                .collect();
            names.include_columns(&ordinary);
            (key.clone(), names)
        })
        .collect()
}

fn plan_saved(
    model: &SemanticModel,
    names: &NameMap,
    (options, experiments): (&PlanOptions, &Experiments),
    sheets: &[&WorksheetSemantics],
    unopened: &BTreeMap<NodeId, String>,
) -> SavedPlan {
    let mut designs = Designs::new();
    let mut worksheets = Vec::new();
    // The saved state of each worksheet, in order, as if no other state existed.
    let mut saved: Vec<Saved> = Vec::new();
    for ws in sheets {
        let mut outcome = plan_worksheet(model, names, options, experiments, ws, &designs);
        if let Some((parameter, why)) = opening::failed_read(&outcome.plan, unopened) {
            outcome.plan = opening::block(model, outcome.plan, parameter, why);
            outcome.designs.clear();
            outcome.folds.clear();
        }
        outcome.plan.controls =
            controls::controls(model, &outcome.plan, &outcome.designs, options.deviation);
        let mut keys = Vec::new();
        for design in outcome.designs {
            let key = design.key();
            designs.insert(key.clone(), design);
            keys.push(key);
        }
        let plan = outcome.plan;
        worksheets.push(plan);
        saved.push((keys, outcome.folds));
    }
    SavedPlan {
        designs,
        worksheets,
        saved,
    }
}

fn finish_plan(
    (model, saved_model): (&SemanticModel, &SemanticModel),
    names: &NameMap,
    (options, experiments): (&PlanOptions, &Experiments),
    sheets: &[&WorksheetSemantics],
    modules: bool,
    SavedPlan {
        mut designs,
        mut worksheets,
        saved,
    }: SavedPlan,
    mut unopened: BTreeMap<NodeId, String>,
) -> Planning {
    let mut diagnostics = Diagnostics::new();
    let openings = plan_openings(
        model,
        names,
        (options, experiments),
        &mut worksheets,
        &mut designs,
        &mut unopened,
    );
    // A later worksheet can add a model column with the name of an earlier one's measure.
    for plan in &mut worksheets {
        if let Some(message) = plan
            .query
            .as_ref()
            .and_then(|q| collision(plan.datasource.as_deref(), q, &designs))
        {
            plan.blockers
                .push(blockers::NAME_COLLISION.raise().at(None, message));
            plan.query = None;
            plan.controls.clear();
        }
    }
    for (plan, ws) in worksheets.iter_mut().zip(sheets) {
        if let Some(query) = &plan.query {
            plan.totals = totals::plan(model, ws, query);
        }
    }
    if modules {
        add_modules(
            model,
            names,
            (options, experiments),
            sheets,
            saved,
            &mut worksheets,
            &mut designs,
        );
    }
    for plan in &worksheets {
        report(plan, &mut diagnostics);
    }
    let mut inputs = variants::plan_inputs(model, options, &worksheets, &openings);
    diagnostics::report_inputs(&inputs, &mut diagnostics);
    let unserved_actions = actions::unserved_actions(model, &worksheets, &inputs);
    let action_plans = actions::action_plans(model, &worksheets, &inputs, &unserved_actions);
    let highlights = actions::highlight_plans(model, &worksheets);
    for unserved in &unserved_actions {
        report_unserved_action(unserved, &mut diagnostics);
    }
    if modules {
        actions::add_unserved_selections(&unserved_actions, &mut worksheets, &mut inputs);
    }
    let fused = fusion::fuse(model, &worksheets, &designs, options);
    let order: Vec<&str> = model.datasources.iter().map(|d| d.name.as_str()).collect();
    let mut designs: Vec<Design> = designs.into_values().collect();
    designs.sort_by_key(|d| {
        order
            .iter()
            .position(|name| *name == d.datasource)
            .unwrap_or(usize::MAX)
    });
    let mut plan = DataPlan {
        workbook: model.workbook.clone(),
        designs: by_datasource(designs),
        inputs,
        worksheets,
        fused,
        requests: Vec::new(),
        unserved_actions,
        actions: action_plans,
        highlights,
        highlighters: model.highlighters.clone(),
    };
    if modules {
        fused_modules::add(model, names, (options, experiments), &mut plan);
    }
    let requests =
        crate::requests::plan_requests(&plan, &crate::requests::dashboards_of(model, &plan));
    // Read in the saved state as the emitter reads it: the model as given.
    plan.requests = crate::requests::split_refused(saved_model, &plan, requests);
    // Last, so that nothing planned can depend on it.
    finishing::add(model, names, options.finishing, &mut plan);
    Planning {
        plan,
        diagnostics,
        deviation: options.deviation,
    }
}

/// The opening query of each parameter a planned worksheet reads that opens on a field's value
/// ([`opening`]), planned against the designs of every worksheet, whose designs gain its
/// columns. One that does not plan there, or whose columns would give a planned query a name
/// collision, is added to `unopened`, and the worksheets that read it are blocked.
fn plan_openings(
    model: &SemanticModel,
    names: &NameMap,
    options: (&PlanOptions, &Experiments),
    worksheets: &mut [WorksheetPlan],
    designs: &mut Designs,
    unopened: &mut BTreeMap<NodeId, String>,
) -> BTreeMap<NodeId, OpeningQuery> {
    let mut out = BTreeMap::new();
    for info in opening::openable(model, options.0) {
        let read = worksheets
            .iter()
            .any(|w| w.query.is_some() && w.parameters.iter().any(|p| p.parameter == info.field));
        if !read || unopened.contains_key(&info.field) {
            continue;
        }
        let planned =
            opening::plan(model, names, options.0, options.1, info, designs).and_then(|planned| {
                let mut trial = designs.clone();
                for design in planned.designs {
                    trial.insert(design.key(), design);
                }
                let collides = worksheets.iter().any(|w| {
                    w.query.as_ref().is_some_and(|q| {
                        collision(w.datasource.as_deref(), q, &trial).is_some()
                            && collision(w.datasource.as_deref(), q, designs).is_none()
                    })
                });
                if collides {
                    return Err(
                        "the query's columns would give a worksheet's measure the name \
                                of a model column"
                            .to_owned(),
                    );
                }
                Ok((planned.query, trial))
            });
        match planned {
            Ok((query, trial)) => {
                *designs = trial;
                out.insert(info.field.clone(), query);
            }
            Err(why) => {
                unopened.insert(info.field.clone(), why);
            }
        }
    }
    for plan in worksheets.iter_mut() {
        if let Some((parameter, why)) = opening::failed_read(plan, unopened) {
            *plan = opening::block(model, plan.clone(), parameter, why);
        }
    }
    out
}

/// Why `query`, of a worksheet of `datasource`, cannot read the model `designs` describe: a
/// measure named as a column of its table.
fn collision(datasource: Option<&str>, query: &QueryPlan, designs: &Designs) -> Option<String> {
    let design = designs
        .values()
        .find(|d| datasource == Some(d.datasource.as_str()) && d.table == query.table)?;
    name_collision(query, design)
}

/// A worksheet's saved state: the keys of its designs (none when it is blocked), and the folds
/// made under it.
type Saved = (Vec<(String, String)>, Vec<Fold>);

/// Each planned worksheet's module, built in order against the designs so far; the designs
/// gain the columns of the states the modules serve. Planning another state never changes a
/// saved plan: a module whose designs would give a saved query a name collision keeps its
/// saved variant served and leaves the others unserved (`nameCollision`), as does a served
/// variant whose query collides with the final designs.
fn add_modules(
    model: &SemanticModel,
    names: &NameMap,
    options: (&PlanOptions, &Experiments),
    sheets: &[&WorksheetSemantics],
    saved: Vec<Saved>,
    worksheets: &mut [WorksheetPlan],
    designs: &mut Designs,
) {
    let collision_construct = blockers::NAME_COLLISION.raise().name().to_owned();
    let mut queries: Vec<Vec<(usize, QueryPlan)>> = vec![Vec::new(); worksheets.len()];
    let entered = crate::template::Entered::new(model, options.0);
    for (i, (ws, (keys, folds))) in sheets.iter().zip(saved).enumerate() {
        if worksheets[i].query.is_none() {
            continue;
        }
        let own: Vec<Design> = keys
            .iter()
            .filter_map(|k| designs.get(k).cloned())
            .collect();
        if own.is_empty() || own.len() != keys.len() {
            continue;
        }
        let Some(built) = variants::build(
            &entered,
            names,
            options,
            ws,
            &worksheets[i],
            folds,
            own,
            designs,
        ) else {
            continue;
        };
        let mut module = built.module;
        let mut trial = designs.clone();
        for design in built.designs {
            trial.insert(design.key(), design);
        }
        let collides = worksheets.iter().any(|w| {
            w.query
                .as_ref()
                .is_some_and(|q| collision(w.datasource.as_deref(), q, &trial).is_some())
        });
        if collides {
            let others: Vec<usize> = built.queries.iter().map(|(v, _)| *v).collect();
            variants::unserve(&mut module, &others, &collision_construct);
        } else {
            *designs = trial;
            queries[i] = built.queries;
        }
        worksheets[i].module = Some(module);
    }
    let all: Vec<Design> = designs.values().cloned().collect();
    for (plan, queries) in worksheets.iter_mut().zip(&queries) {
        let colliding: Vec<usize> = queries
            .iter()
            .filter(|(_, q)| collision(plan.datasource.as_deref(), q, designs).is_some())
            .map(|(v, _)| *v)
            .collect();
        if let (false, Some(module)) = (colliding.is_empty(), &mut plan.module) {
            variants::unserve(module, &colliding, &collision_construct);
        }
        let served: Vec<QueryPlan> = plan
            .query
            .iter()
            .cloned()
            .chain(queries.iter().map(|(_, q)| q.clone()))
            .collect();
        domain_modules::add(model, options.0.deviation, &all, plan, &served);
    }
    for ((plan, ws), queries) in worksheets.iter_mut().zip(sheets).zip(&queries) {
        totals::add_modules(model, ws, plan, queries, options.0.deviation);
    }
}

/// One physical design per data source: the model tables of its designs (one per staged table
/// a planned worksheet reads), sorted by name.
fn by_datasource(designs: Vec<Design>) -> Vec<PhysicalDesign> {
    let mut out: Vec<PhysicalDesign> = Vec::new();
    for design in designs {
        let finished = design.finish();
        match out.last_mut() {
            Some(last) if last.datasource == finished.datasource => {
                last.tables.extend(finished.tables);
                last.tables.sort_by(|a, b| a.name.cmp(&b.name));
                last.relationships.extend(finished.relationships);
                last.relationships.sort();
                last.relationships.dedup();
            }
            _ => out.push(finished),
        }
    }
    out
}
