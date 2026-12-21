//! One worksheet through the planner: binding to its data source's staged table, the phases
//! in the order of operations, the deliberate deviations, and trial emission in both engines.
//!
//! The phases run in a fixed order, because the names of design columns depend on the order
//! in which they are first asked for: grain, dimensions, filters, measures, level-of-detail
//! values, result columns, engine checks.

use std::collections::{BTreeMap, BTreeSet};

use rfm_ir::NodeId;
use rfm_ir::calc::LodKind;
use rfm_ir::plan::{
    BinaryOperator, Blocker, ColumnDefinition, ColumnRef, DayOfWeek, ExistenceRule, ExprNode,
    FilterOrigin, FilterPredicate, FilterShape, LodRealization, LodValue, ManualRank, Measure,
    MeasureFilter, NothingReason, OrderValue, OrderValueLeftOut, PlanWarning, QueryFilter,
    QueryPlan, RowExistence, ScalarType, SetDependency, ShowsNothing, TableCalcFilter, TypedExpr,
    UnaryOperator, WorksheetPlan,
};
use rfm_ir::semantic::{
    ActionType, AggregateFunction, ColumnInstance, FieldKind, FilterInfo, FilterKind, FilterScope,
    MemberMode, Place, SemanticModel, Stage, ViewRole, WorksheetSemantics,
};

use super::ROWS_COLUMN;
use super::design::{Design, unbracket, unique};
use super::filters::FinishedFilter;
use super::grain::{Obstacle, group_by};
use super::lod::context_removes_rows;
use super::measures::{Unpivot, measure_names_driver};
use super::options::{Deviation, Experiments, PlanOptions};
use super::order_values::OrderView;
use super::param_aggregates::lower_measure_defaults;
use super::params::parameter_effects;
use super::result::Finished;
use super::table_calcs::PendingCalc;
use crate::blockers::{self as b, Raise};
use crate::expr::{DateSettings, Fold, Lowering};
use crate::names::{NameMap, SourceBinding};

/// The planning state of one worksheet.
#[derive(Clone)]
pub(super) struct Sheet<'a> {
    pub(super) model: &'a SemanticModel,
    pub(super) ws: &'a WorksheetSemantics,
    pub(super) options: PlanOptions,
    /// [`Experiments::sort_measures`].
    pub(super) sort_measures: bool,
    /// [`Experiments::conditions`].
    pub(super) conditions: bool,
    /// Whether the data source is a model of several logical tables (rule S1: Tableau's summary
    /// data does not list a measure the view is only sorted by).
    pub(super) several_tables: bool,
    pub(super) defer_measure_defaults: bool,
    pub(super) design: Design,
    pub(super) lowering: Lowering<'a>,
    pub(super) blockers: Vec<Blocker>,
    /// A named refusal already explains why the nested Spark windows cannot be emitted.
    pub(super) spark_nesting_refused: bool,
    /// What the plan answers over budget ([`WorksheetPlan::warnings`]).
    pub(super) warnings: Vec<PlanWarning>,
    /// The rank column ordering each text dimension a table calculation runs along, by the
    /// dimension's instance ([`ColumnDefinition::Rank`](rfm_ir::plan::ColumnDefinition::Rank)).
    pub(super) ranks: BTreeMap<NodeId, ColumnRef>,
    /// Query-local ranks for manual sorts, by sorted dimension instance.
    pub(super) manual_ranks: BTreeMap<NodeId, ManualRank>,
    /// The rows the context filters keep that every FIXED window of this pass is computed over
    /// (rule L7), as preset for the second pass.
    pub(super) context_rows: Option<TypedExpr>,
    /// Set by the first pass when a FIXED window was lowered before the context filters were
    /// known and they can be computed over: the worksheet is planned again with them.
    pub(super) replan: Option<TypedExpr>,
    /// The lowering the design's names were primed with (`naming.rs`): the sheet's own lowering
    /// before planning changes it.
    pub(super) primed: Lowering<'a>,
    /// The constructs that block the worksheet with the values that order headers by a field
    /// ([`super::order_values`]), when it is planned again without them; `None` when the query
    /// returns them.
    pub(super) order_values_blocked: Option<String>,
    /// The values returned that order headers by a field.
    pub(super) order_values: Vec<OrderValue>,
    /// The headers sorted by a field whose value per member is left out
    /// ([`WorksheetPlan::order_values_left_out`]).
    pub(super) order_values_left_out: Vec<OrderValueLeftOut>,
}

/// The designs of a plan so far, by data source and relation ([Design::key]).
pub(super) type Designs = BTreeMap<(String, String), Design>;

/// One worksheet planned: its plan, the designs it keeps when it planned (one, or two across a
/// relationship), the physical fields it reads (by name), and the conditions on parameters the
/// plan depends on (empty when the worksheet is blocked).
pub(super) struct Outcome {
    pub(super) plan: WorksheetPlan,
    pub(super) designs: Vec<Design>,
    pub(super) reads: BTreeSet<String>,
    pub(super) folds: Vec<Fold>,
}

/// One worksheet planned in `model`'s state, with every action input that keeps every row in
/// this state ([`unread_actions`]) left out unless the worksheet plans with it to the same
/// text: an action filter that keeps every row is not in Tableau's query, so it changes
/// neither what the worksheet plans against nor whether it plans. Left out, the input is not
/// read in this state ([`deferred_inputs`]); a state in which it keeps fewer rows is planned
/// with it (`docs/spikes/filters.md`, eighth pass).
pub(super) fn plan_worksheet(
    model: &SemanticModel,
    names: &NameMap,
    options: &PlanOptions,
    experiments: &Experiments,
    ws: &WorksheetSemantics,
    designs: &Designs,
) -> Outcome {
    let restored;
    let model = match (options.deviation, nothing_ticked(model, ws)) {
        (Some(Deviation::NothingTickedKeepsLast), Some(nothing)) => {
            match keeping_saved(model, &nothing.filter) {
                Some(kept) => {
                    restored = kept;
                    &restored
                }
                None => model,
            }
        }
        _ => model,
    };
    let unread = unread_actions(model, ws, options.deviation);
    let full = plan_sheet(model, names, options, experiments, ws, designs);
    if unread.is_empty() {
        return full;
    }
    let mut bare_ws = ws.clone();
    bare_ws.filters.retain(|f| !unread.contains(f));
    let bare = plan_sheet(model, names, options, experiments, &bare_ws, designs);
    if same_query(&full.plan, &bare.plan) {
        full
    } else {
        bare
    }
}

/// Why `ws` shows nothing in `model`'s state, whatever the data holds: it draws Measure Values
/// (once, with Measure Names at most once and no other measure on its shelves or marks cards)
/// and its one filter on Measure Names, its own and not a context filter, ticks no measure.
/// Tableau then draws no mark, no header and no axis, and its control reads "(None)"; a
/// capture shows it for a view of Measure Values, Measure Names on colour and one dimension.
/// Only a state's step empties the filter here (it keeps the saved kind in `saved`): a saved
/// `emptyLevel` is not known to mean nothing ticked (a captured one draws its measures), so it
/// and any other shape with nothing ticked are planned as before (and blocked there). So is a
/// filter that an action or a parameter drives, or that an action or a scenario adds: the
/// evidence is a control a user empties.
pub(super) fn nothing_ticked(
    model: &SemanticModel,
    ws: &WorksheetSemantics,
) -> Option<ShowsNothing> {
    let kind_of = |id: &NodeId| {
        model
            .instance(id)
            .and_then(|i| i.field.as_ref())
            .and_then(|f| model.field(f))
            .map(|f| f.kind)
    };
    let mut names = BTreeSet::new();
    let mut values = BTreeSet::new();
    for usage in &ws.usages {
        if !matches!(
            usage.place,
            Place::Rows | Place::Columns | Place::Encoding { .. }
        ) {
            continue;
        }
        let Some(id) = usage.field.instance.as_ref() else {
            continue;
        };
        match kind_of(id) {
            Some(FieldKind::MeasureNames) => {
                names.insert(id);
            }
            Some(FieldKind::MeasureValues) => {
                values.insert(id);
            }
            _ if model
                .instance(id)
                .is_some_and(|i| i.role == ViewRole::Measure) =>
            {
                return None;
            }
            _ => {}
        }
    }
    if values.len() != 1 || names.len() > 1 {
        return None;
    }
    let filters: Vec<&FilterInfo> = ws
        .filters
        .iter()
        .filter_map(|id| model.filter(id))
        .filter(|f| {
            f.field
                .field
                .as_ref()
                .and_then(|id| model.field(id))
                .is_some_and(|f| f.kind == FieldKind::MeasureNames)
        })
        .collect();
    let [filter] = filters.as_slice() else {
        return None;
    };
    // A user emptying the control is what was captured: an action's clearing state or a
    // parameter written into the filter is not shown to empty the view the same way.
    let driven = measure_names_driver(filter).is_some();
    let own = matches!(&filter.scope, FilterScope::Worksheet { worksheet } if *worksheet == ws.id);
    let none = match &filter.kind {
        FilterKind::Members {
            mode: MemberMode::None,
            ..
        } => true,
        FilterKind::Members {
            mode: MemberMode::Include,
            members,
            ranges,
        } => members.is_empty() && ranges.is_empty(),
        _ => false,
    };
    (own && !driven && !filter.context && none && filter.saved.is_some()).then(|| ShowsNothing {
        reason: NothingReason::NoMeasureTicked,
        filter: filter.id.clone(),
        origin: super::filters::origin(model, filter),
    })
}

/// `model` with `filter` back at what it keeps in the workbook's saved state, when a state
/// replaced it ([`Deviation::NothingTickedKeepsLast`]).
fn keeping_saved(model: &SemanticModel, filter: &NodeId) -> Option<SemanticModel> {
    let saved = model.filter(filter)?.saved.clone()?;
    let mut kept = model.clone();
    let info = kept.filters.iter_mut().find(|f| f.id == *filter)?;
    info.kind = saved;
    info.saved = None;
    Some(kept)
}

/// Whether two plans of one worksheet send the same query from the same data source: the same
/// table and the same text but for the numbering of the filter variables (an input that keeps
/// every row keeps its number in the plan that has it). A plan without a query, or whose text
/// cannot be written, is the same as no other.
fn same_query(a: &WorksheetPlan, b: &WorksheetPlan) -> bool {
    let text = |plan: &WorksheetPlan| {
        plan.query.as_ref().and_then(|q| {
            crate::dax::query(q)
                .ok()
                .map(|t| (q.table.clone(), renumbered_filters(&t)))
        })
    };
    a.datasource == b.datasource && matches!((text(a), text(b)), (Some(x), Some(y)) if x == y)
}

/// `text` with each filter variable (`__filter<n>`) renumbered in the order of its first
/// occurrence.
fn renumbered_filters(text: &str) -> String {
    const VAR: &str = "__filter";
    let mut seen: Vec<&str> = Vec::new();
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(VAR) {
        let tail = &rest[at + VAR.len()..];
        let digits = tail.bytes().take_while(u8::is_ascii_digit).count();
        let (number, after) = tail.split_at(digits);
        out.push_str(&rest[..at + VAR.len()]);
        if !number.is_empty() {
            let n = match seen.iter().position(|s| *s == number) {
                Some(n) => n,
                None => {
                    seen.push(number);
                    seen.len() - 1
                }
            };
            out.push_str(&(n + 1).to_string());
        }
        rest = after;
    }
    out.push_str(rest);
    out
}

/// The filters of `ws` that an action input sets, on a target that saved none
/// ([`super::actions::with_action_filters`]) or saved one on the action's generated field, and
/// that keep every row in `model`'s state: the workbook's saved state under a clearing that
/// shows all values or keeps the last selection, or a state that wrote every member.
pub(super) fn unread_actions(
    model: &SemanticModel,
    ws: &WorksheetSemantics,
    deviation: Option<Deviation>,
) -> Vec<NodeId> {
    ws.filters
        .iter()
        .filter_map(|id| model.filter(id))
        .filter(|f| {
            super::actions::action_input(model, f).is_some()
                && match (&f.kind, &f.saved) {
                    (FilterKind::Members { mode, .. }, None) if *mode == MemberMode::All => {
                        super::actions::clearing_keeps(model, f, deviation)
                            .is_ok_and(|k| k.is_none())
                    }
                    (
                        FilterKind::Members {
                            mode,
                            members,
                            ranges,
                        },
                        Some(_),
                    ) => {
                        *mode == MemberMode::All
                            || (*mode == MemberMode::Exclude
                                && members.is_empty()
                                && ranges.is_empty())
                    }
                    _ => false,
                }
        })
        .map(|f| f.id.clone())
        .collect()
}

/// An action input a planned worksheet does not read in the state it was planned in: its id,
/// shape and the types of its fields' values, as declared.
pub(super) struct DeferredInput {
    pub(super) id: String,
    pub(super) shape: FilterShape,
    pub(super) value_types: Vec<ScalarType>,
}

/// The action inputs [`plan_worksheet`] left out of `plan`, planned in `model`'s state: none
/// when the worksheet is blocked.
pub(super) fn deferred_inputs(
    model: &SemanticModel,
    plan: &WorksheetPlan,
    deviation: Option<Deviation>,
) -> Vec<DeferredInput> {
    let (Some(query), Some(ws)) = (&plan.query, model.worksheet(&plan.worksheet)) else {
        return Vec::new();
    };
    unread_actions(model, ws, deviation)
        .iter()
        .filter(|id| !query.filters.iter().any(|f| &f.filter == *id))
        .filter_map(|id| {
            let filter = model.filter(id)?;
            let (id, shape) = super::actions::action_input_id(model, filter)?;
            let (_, fields) = super::actions::action_input(model, filter)?;
            let value_types = fields
                .iter()
                .map(super::actions::ActionField::value_type)
                .collect::<Option<Vec<_>>>()?;
            Some(DeferredInput {
                id,
                shape,
                value_types,
            })
        })
        .collect()
}

pub(super) fn plan_sheet(
    model: &SemanticModel,
    names: &NameMap,
    options: &PlanOptions,
    experiments: &Experiments,
    ws: &WorksheetSemantics,
    designs: &Designs,
) -> Outcome {
    plan_sheet_with_defaults(model, names, options, experiments, ws, designs, false)
}

pub(super) fn plan_sheet_with_defaults(
    model: &SemanticModel,
    names: &NameMap,
    options: &PlanOptions,
    experiments: &Experiments,
    ws: &WorksheetSemantics,
    designs: &Designs,
    defer_measure_defaults: bool,
) -> Outcome {
    let (outcome, ordered) = plan_sheet_with(
        model,
        names,
        options,
        experiments,
        ws,
        designs,
        (None, defer_measure_defaults),
    );
    // A value that orders a header never blocks the worksheet: planned again without, and
    // each value left out names what blocked it.
    if ordered && !outcome.plan.blockers.is_empty() {
        let constructs: BTreeSet<&str> = outcome
            .plan
            .blockers
            .iter()
            .map(|b| b.construct.as_str())
            .collect();
        let constructs = constructs.into_iter().collect::<Vec<_>>().join(", ");
        return plan_sheet_with(
            model,
            names,
            options,
            experiments,
            ws,
            designs,
            (Some(constructs), defer_measure_defaults),
        )
        .0;
    }
    outcome
}

/// [`plan_sheet`], with the values that order headers, or without them when `order_values_blocked`
/// names what blocked the worksheet with them; and whether it planned any.
fn plan_sheet_with(
    model: &SemanticModel,
    names: &NameMap,
    options: &PlanOptions,
    experiments: &Experiments,
    ws: &WorksheetSemantics,
    designs: &Designs,
    (order_values_blocked, defer_measure_defaults): (Option<String>, bool),
) -> (Outcome, bool) {
    let mut plan = WorksheetPlan {
        worksheet: ws.id.clone(),
        finishing: None,
        name: ws.name.clone(),
        datasource: None,
        query: None,
        nothing: None,
        blockers: Vec::new(),
        parameters: Vec::new(),
        module: None,
        controls: Vec::new(),
        guards: Vec::new(),
        totals: Vec::new(),
        warnings: Vec::new(),
        order_values_left_out: Vec::new(),
    };
    let blocked = |plan: WorksheetPlan| Outcome {
        plan,
        designs: Vec::new(),
        reads: BTreeSet::new(),
        folds: Vec::new(),
    };
    let datasource = match ws.datasources.as_slice() {
        [one] => one,
        [] => {
            plan.blockers.push(
                b::NO_DATASOURCE
                    .raise()
                    .at(None, "the worksheet uses no data source"),
            );
            return (blocked(plan), false);
        }
        many => {
            plan.blockers.push(b::MULTIPLE_DATASOURCES.raise().at(
                None,
                format!("the worksheet uses {} data sources (blending)", many.len()),
            ));
            return (blocked(plan), false);
        }
    };
    plan.datasource = Some(datasource.clone());
    if let Some(nothing) = nothing_ticked(model, ws) {
        plan.nothing = Some(nothing);
        return (blocked(plan), false);
    }
    let Some(binding) = names.sources.get(datasource) else {
        plan.blockers.push(
            b::UNSTAGED_SOURCE
                .member("other")
                .at(None, "the data source is not staged"),
        );
        return (blocked(plan), false);
    };
    if binding.tables.len() > 1 {
        let outcome = plan_logical_table(
            model,
            names,
            options,
            experiments,
            ws,
            designs,
            plan,
            binding,
        );
        return (outcome, false);
    }
    let key = (
        datasource.clone(),
        binding
            .tables
            .first()
            .map(|t| t.relation.clone())
            .unwrap_or_default(),
    );
    let mut design = match designs.get(&key) {
        Some(d) => d.clone(),
        None => match Design::new(model, datasource, binding) {
            Some(d) => d,
            None => {
                let mut message = "the data source has no staged table".to_owned();
                if !binding.problems.is_empty() {
                    message = format!("{message}: {}", binding.problems.join("; "));
                }
                let cause = binding.unstaged_cause.unwrap_or("other");
                plan.blockers
                    .push(b::UNSTAGED_SOURCE.member(cause).at(None, message));
                return (blocked(plan), false);
            }
        },
    };
    if options.deviation == Some(Deviation::RelationshipAsInnerJoin) {
        design.join_related(&binding.relationships);
    }
    let lowering = |context_rows: Option<TypedExpr>| {
        let mut lowering = Lowering::new(model, binding);
        lowering.drop_fixed_partition =
            options.deviation == Some(Deviation::FixedIgnoresDimensions);
        lowering.nested_value_recomputed =
            options.deviation == Some(Deviation::NestedValueRecomputed);
        if let Some(info) = model.datasources.iter().find(|d| &d.name == datasource) {
            lowering.dates = DateSettings::of(info);
        }
        if options.deviation == Some(Deviation::WeekStartShifted) {
            lowering.dates.week_start = lowering.dates.week_start.map(DayOfWeek::next);
        }
        lowering.params.other_value = options.deviation == Some(Deviation::ParameterOtherValue);
        lowering.params.other_branch = options.deviation == Some(Deviation::ParameterOtherBranch);
        lowering.params.clock = options.reading();
        lowering.invert_sets = options.deviation == Some(Deviation::SetMembershipInverted);
        lowering.reverse_boolean_order = options.deviation == Some(Deviation::BooleanOrderReversed);
        lowering.ignore_groups = options.deviation == Some(Deviation::GroupIgnored);
        lowering.bins_round_up = options.deviation == Some(Deviation::BinRoundsUp);
        lowering.make_datetime_deviation = options.deviation.filter(|deviation| {
            matches!(
                deviation,
                Deviation::MakeDateTimeClockOfDate | Deviation::MakeDateTimeHourShifted
            )
        });
        lowering.nested_lod_deviation = options.deviation.filter(|d| {
            matches!(
                d,
                Deviation::NestedFixedRowValue
                    | Deviation::NestedFixedInOuterPartition
                    | Deviation::ExcludeSummedPerRow
            )
        });
        lowering.constants_per_mark = binding
            .tables
            .first()
            .is_some_and(|t| t.logical_table.is_some())
            && options.deviation != Some(Deviation::ConstantSumOverRows);
        lowering.maps = experiments.maps;
        lowering.opening = ws.id.kind() == super::opening::OPENING.as_str();
        lowering.context_rows = context_rows;
        lowering
    };
    design.naming.prime(&lowering(None), datasource);
    let several_tables = binding
        .tables
        .first()
        .is_some_and(|t| t.logical_table.is_some());
    let mut sheet = Sheet {
        model,
        ws,
        options: *options,
        sort_measures: experiments.sort_measures,
        conditions: experiments.conditions,
        several_tables,
        defer_measure_defaults,
        design: design.clone(),
        lowering: lowering(None),
        blockers: Vec::new(),
        spark_nesting_refused: false,
        warnings: Vec::new(),
        ranks: BTreeMap::new(),
        manual_ranks: BTreeMap::new(),
        context_rows: None,
        replan: None,
        primed: lowering(None),
        order_values_blocked: order_values_blocked.clone(),
        order_values: Vec::new(),
        order_values_left_out: Vec::new(),
    };
    let mut query = sheet.plan();
    if let Some(rows) = sheet.replan.take() {
        // Rule L7: plan again with every FIXED window over the rows the context filters keep.
        design
            .naming
            .prime(&lowering(Some(rows.clone())), datasource);
        sheet = Sheet {
            model,
            ws,
            options: *options,
            sort_measures: experiments.sort_measures,
            conditions: experiments.conditions,
            several_tables,
            defer_measure_defaults,
            design,
            lowering: lowering(Some(rows.clone())),
            blockers: Vec::new(),
            spark_nesting_refused: false,
            warnings: Vec::new(),
            ranks: BTreeMap::new(),
            manual_ranks: BTreeMap::new(),
            context_rows: Some(rows.clone()),
            replan: None,
            primed: lowering(Some(rows)),
            order_values_blocked,
            order_values: Vec::new(),
            order_values_left_out: Vec::new(),
        };
        query = sheet.plan();
    }
    // Off, rule S1 is not applied and every sort-by measure the result would not return blocks.
    let sort_listed = !sheet.sort_measures || sheet.sort_measure_listed();
    if let Some(q) = query.as_mut() {
        sheet.apply_time_grid(q);
    }
    let trial = if defer_measure_defaults {
        query.as_ref().map(|q| {
            let mut q = q.clone();
            lower_measure_defaults(&mut q);
            q
        })
    } else {
        None
    };
    if let Some(q) = trial.as_ref().or(query.as_ref()) {
        sheet.check_quadratic_windows(q);
        sheet.check_computed_combinations(q);
        sheet.check_computed_filters(q);
        sheet.check_grouping_members(q);
        sheet.check_case_variants(q);
        for function in fixed_grain_aggregates(model, q, &sheet.design, options.deviation) {
            sheet.block(
                b::FIXED_GRAIN_AGGREGATE.raise(),
                None,
                format!(
                    "{function} of a row-level value that reads fields only through FIXED values, \
                     where no form over the combinations of their dimensions is proven: Tableau \
                     takes such a value once per combination, not once per row (rule L9 takes \
                     SUM, COUNT and AVG of one model column in a measure)"
                ),
            );
        }
        for operator in cross_engine_comparisons(q, &sheet.design) {
            sheet.block(
                b::CROSS_ENGINE_COMPARISON.raise(),
                None,
                format!(
                    "a comparison ({operator}) of a real sum the query computes with one the \
                     derive step stages (a FIXED value): the two engines add the same values in \
                     another order and can differ in the last bits where Tableau, adding both \
                     in one engine, shows them equal"
                ),
            );
        }
        if binding
            .tables
            .first()
            .is_some_and(|t| t.logical_table.is_some())
        {
            let violated = options.deviation == Some(Deviation::ConstantSumOverRows);
            for function in counted_constants(model, q, &sheet.design, violated) {
                sheet.block(
                    b::CONSTANT_AGGREGATE.raise(),
                    None,
                    format!(
                        "{function} of a value that reads no field, in a data source of several \
                         logical tables: Tableau takes it once per mark, not once per row of a \
                         table (rule M3)"
                    ),
                );
            }
        }
    }
    if let Some(q) = trial.as_ref().or(query.as_ref())
        && let Err(e) = crate::dax::query(q)
    {
        sheet.emit_refused(&b::DAX, e.unsupported_key(), e.to_string());
        query = None;
    }
    if !sheet.spark_nesting_refused
        && let Err(e) =
            crate::sql::derive_sql_with(&sheet.design.clone().finish(), options.deviation)
    {
        sheet.emit_refused(&b::SPARK, e.unsupported_key(), e.to_string());
        query = None;
    }
    let Sheet {
        design,
        lowering,
        mut blockers,
        mut warnings,
        order_values,
        mut order_values_left_out,
        ..
    } = sheet;
    let ordered = !order_values.is_empty();
    let parameters = parameter_effects(&lowering);
    let folds = lowering.params.folds();
    let reads = lowering.reads;
    if let Some(q) = &mut query {
        q.sets = set_dependencies(model, &lowering.sets);
    }
    blockers.extend(lowering.blockers);
    if blockers.is_empty()
        && let Some(q) = &query
    {
        let lost = super::guard::lost_fields(model, ws, trial.as_ref().unwrap_or(q), sort_listed);
        // The deviation leaves out measures of the view on purpose: its plan must reach G1 and
        // fail there, not block.
        let deliberate = options.deviation == Some(Deviation::MeasureNamesFilterApplied);
        blockers.extend(
            lost.into_iter()
                .filter(|l| !(deliberate && l.construct == "lostField:measure")),
        );
    }
    blockers.sort();
    blockers.dedup();
    plan.blockers = blockers;
    if plan.blockers.is_empty()
        && let Some(query) = query
    {
        // A blocked worksheet has no plan for the record to describe: what was lowered before
        // the blocker is not what the plan would read.
        plan.parameters = parameters;
        plan.guards = crate::dax::runtime_guards(trial.as_ref().unwrap_or(&query));
        warnings.sort();
        warnings.dedup();
        plan.warnings = warnings;
        order_values_left_out.sort();
        order_values_left_out.dedup();
        plan.order_values_left_out = order_values_left_out;
        plan.query = Some(query);
        let outcome = Outcome {
            plan,
            designs: vec![design],
            reads,
            folds,
        };
        return (outcome, ordered);
    }
    let outcome = Outcome {
        plan,
        designs: Vec::new(),
        reads,
        folds: Vec::new(),
    };
    (outcome, ordered)
}

/// A worksheet of a data source of several staged tables.
///
/// Tableau resolves a relationship model per worksheet: the query reads only the logical
/// tables that hold a field the worksheet uses (on a shelf, in a calculation, in a filter of
/// any stage, data source filters included), and joins them only then. A worksheet that reads
/// one logical table is therefore planned against that table alone, with no join and no
/// fan-out. A worksheet that reads several tables of one relationship tree, its measures all on
/// one of them, is planned across model relationships (rule R2, [`super::relationships`];
/// switched off by `Experiments::relationships`). A count of a logical table's rows reads that
/// table (rule R2.10): it is planned against the table it counts, never the table the other
/// fields happen to read.
/// Any other that reads several, and every data source whose tables are the inputs of a join
/// rather than logical tables, is blocked (multipleTables).
#[allow(clippy::too_many_arguments)]
fn plan_logical_table(
    model: &SemanticModel,
    names: &NameMap,
    options: &PlanOptions,
    experiments: &Experiments,
    ws: &WorksheetSemantics,
    designs: &Designs,
    mut plan: WorksheetPlan,
    binding: &SourceBinding,
) -> Outcome {
    let datasource = plan.datasource.clone().unwrap_or_default();
    // Plan as if every column were in one table, to learn which fields the worksheet reads
    // and what else blocks it; the query and the design are discarded.
    let probe = plan_sheet(
        model,
        &one_table(names, &datasource, binding),
        options,
        experiments,
        ws,
        &Designs::new(),
    );
    let mut uncounted = None;
    let relations: BTreeSet<&str> = probe
        .reads
        .iter()
        .filter_map(|f| match binding.counted_relation(f) {
            Some(Some(relation)) => Some(relation),
            Some(None) => {
                uncounted = Some(f.as_str());
                None
            }
            None => binding.fields.get(f).map(|c| c.relation.as_str()),
        })
        .collect();
    let logical = binding.tables.iter().all(|t| t.logical_table.is_some());
    // A count of a logical table's rows (rule R2.10) is planned on that table; one whose table
    // is not staged has no table to count.
    if logical && let Some(field) = uncounted {
        plan.blockers = probe.plan.blockers;
        plan.blockers.push(b::MULTIPLE_TABLES.raise().at(
            None,
            format!(
                "the worksheet counts the rows of the logical table {field}, which is not staged"
            ),
        ));
        plan.blockers.sort();
        plan.blockers.dedup();
        return Outcome {
            plan,
            designs: Vec::new(),
            reads: probe.reads,
            folds: Vec::new(),
        };
    }
    let counted: BTreeSet<&str> = probe
        .reads
        .iter()
        .filter_map(|f| binding.counted_relation(f).flatten())
        .collect();
    let plan_across = super::relationships::Across {
        model,
        names,
        options,
        experiments,
        ws,
        designs,
        datasource: &datasource,
        binding,
    };
    let join_refusal = || {
        if !logical || !experiments.relationships {
            return None;
        }
        if !probe.plan.blockers.is_empty() {
            return plan_across.blocked_join_grain();
        }
        if relations.len() == 1 {
            return plan_across.hidden_join_sort(
                relations.first()?,
                probe.designs.first()?,
                probe.plan.query.as_ref()?,
            );
        }
        None
    };
    if let Some(reason) = join_refusal()
        && let Some(member) = reason.member
    {
        plan.blockers = probe.plan.blockers;
        plan.blockers
            .push(b::MULTIPLE_TABLES.member(member).at(None, reason.message));
        plan.blockers.sort();
        plan.blockers.dedup();
        return Outcome {
            plan,
            designs: Vec::new(),
            reads: probe.reads,
            folds: Vec::new(),
        };
    }
    if logical && let [relation] = relations.iter().copied().collect::<Vec<_>>().as_slice() {
        return plan_sheet(
            model,
            &restrict(names, &datasource, binding, relation),
            options,
            experiments,
            ws,
            designs,
        );
    }
    let mut across = None;
    if logical
        && experiments.relationships
        && relations.len() >= 2
        && probe.plan.blockers.is_empty()
    {
        let tables = relations.iter().copied().collect::<Vec<_>>();
        match plan_across.plan(&tables, &counted, plan.clone(), probe.reads.clone()) {
            Ok(outcome) => return outcome,
            Err(reason) => across = Some(reason),
        }
    }
    let construct = across.as_ref().and_then(|why| why.member).map_or_else(
        || b::MULTIPLE_TABLES.raise(),
        |member| b::MULTIPLE_TABLES.member(member),
    );
    let message = if !logical {
        format!(
            "the data source reads {} physical tables that are not separate logical tables",
            binding.tables.len()
        )
    } else if relations.is_empty() {
        // Lowering stops at a field's first blocker, so a blocked worksheet's reads can be
        // incomplete: which tables it reads is not known until that blocker is supported.
        if !probe.plan.blockers.is_empty() {
            plan.blockers = probe.plan.blockers;
            return Outcome {
                plan,
                designs: Vec::new(),
                reads: probe.reads,
                folds: Vec::new(),
            };
        }
        // Rule M2: a worksheet of constants (rule M1) reads no table for its values; only
        // whether its one group exists depends on the data, and it is planned against the root
        // logical table, whose row count decides it.
        if let Some(query) = &probe.plan.query
            && reads_no_row_count(query)
            && let Some(root) = root_relation(binding)
        {
            return plan_sheet(
                model,
                &restrict(names, &datasource, binding, root),
                options,
                experiments,
                ws,
                designs,
            );
        }
        "the worksheet reads no column but aggregates over rows (a count or sum of a \
         constant): which logical table's rows Tableau aggregates is not established"
            .to_owned()
    } else {
        let captions: Vec<&str> = binding
            .tables
            .iter()
            .filter(|t| relations.contains(t.relation.as_str()))
            .filter_map(|t| t.logical_table.as_deref())
            .collect();
        let why = match across {
            Some(reason) => format!("rule R2 does not plan it ({})", reason.message),
            None if experiments.relationships => "it is planned across model relationships \
                 (rule R2) once its other blockers are supported"
                .to_owned(),
            None => "a query across a relationship is not planned yet".to_owned(),
        };
        format!(
            "the worksheet reads {} related logical tables ({}); {why}",
            captions.len(),
            captions.join(", "),
        )
    };
    plan.blockers = probe.plan.blockers;
    plan.blockers.push(construct.at(None, message));
    plan.blockers.sort();
    plan.blockers.dedup();
    Outcome {
        plan,
        designs: Vec::new(),
        reads: probe.reads,
        folds: Vec::new(),
    }
}

/// The sets read, with the set actions that change their members (provenance: the query is
/// planned for the saved members).
fn set_dependencies(model: &SemanticModel, sets: &BTreeSet<NodeId>) -> Vec<SetDependency> {
    sets.iter()
        .map(|set| {
            let mut actions: Vec<NodeId> = model
                .actions
                .iter()
                .filter(|a| a.action_type == ActionType::Set && a.set.as_ref() == Some(set))
                .map(|a| a.id.clone())
                .collect();
            actions.sort();
            actions.dedup();
            SetDependency {
                set: set.clone(),
                actions,
            }
        })
        .collect()
}

/// One planned dimension of the view.
pub(super) struct Dimension {
    pub(super) instance: NodeId,
    pub(super) oracle_field: String,
    pub(super) column: ColumnRef,
    pub(super) value_type: ScalarType,
}

/// One planned measure, before level-of-detail values are placed.
pub(super) struct PendingMeasure {
    pub(super) instance: NodeId,
    pub(super) oracle_field: String,
    pub(super) name: String,
    /// The state its design columns are named after (`docs/spikes/parameters.md`, P3).
    pub(super) state: String,
    pub(super) expr: TypedExpr,
    pub(super) running_sum: Option<RunningSum>,
    /// The table calculation computing the instance's value; `expr` is then a query measure
    /// only when the calculation has no output step.
    pub(super) calc: Option<PendingCalc>,
}

pub(super) struct RunningSum {
    pub(super) order_by: Vec<NodeId>,
    pub(super) partition_by: Vec<NodeId>,
}

impl<'a> Sheet<'a> {
    /// The model column computing `expr` ([`Design::column`]), its name decided from the
    /// model first when it is a new derived column.
    pub(super) fn column(
        &mut self,
        expr: &TypedExpr,
        label: &str,
        represents: &[&NodeId],
    ) -> ColumnRef {
        if self.design.needs_name(expr) {
            self.design.naming.decide(expr, &self.primed, self.model);
        }
        self.design.column(expr, label, represents)
    }

    pub(super) fn block(
        &mut self,
        raise: Raise,
        node: Option<&NodeId>,
        message: impl Into<String>,
    ) {
        self.blockers.push(raise.at(node, message));
    }

    /// Rule L9: `SUM`, `COUNT` or `AVG` of a row-level value read only through FIXED values
    /// (`{FIXED [d] : SUM(x)} / {FIXED : SUM(x)}`, a model column holding the ratio on every
    /// row) is taken once per combination of the union of the FIXED values' dimensions within
    /// the mark, not once per row. Each such aggregate of a measure becomes the aggregate of a
    /// level-of-detail value held in that column, with those dimensions as model columns and
    /// the ones the view does not group by to iterate: `lod_aggregate` then writes it as the
    /// value once per mark (`MIN`) when every dimension is grouped by, and over
    /// `SUMMARIZE(table, those dimensions, column)` otherwise, the form proven for one FIXED
    /// value. An `AVG` whose every dimension is grouped by or held to one member keeps its
    /// proven form (rule L8): each combination then fills the whole mark. Aggregates in a table
    /// calculation's expression or in a value computed in the query (a total) are left to
    /// [`fixed_grain_aggregates`], which blocks them. Under the deviation
    /// [`Deviation::FixedGrainOverRows`] nothing is rewritten, and the aggregates are taken
    /// over rows; under [`Deviation::FixedGrainOncePerMark`] nothing is iterated.
    fn fixed_grain_values(
        &mut self,
        measures: &mut [Measure],
        lods: &mut Vec<LodValue>,
        group_by: &[ColumnRef],
        filters: &[QueryFilter],
    ) {
        if self.options.deviation == Some(Deviation::FixedGrainOverRows) {
            return;
        }
        let model = self.model;
        let mut taken: BTreeSet<String> = measures
            .iter()
            .map(|m| m.name.to_ascii_lowercase())
            .chain(lods.iter().map(|l| l.name.to_ascii_lowercase()))
            .collect();
        for m in measures.iter_mut() {
            if is_table_count(model, &m.instance) {
                continue;
            }
            let instance = m.instance.clone();
            let expr = m.expr.clone();
            m.expr = super::table_calcs::map_expr(expr, &mut |n| {
                let ExprNode::Aggregate {
                    function,
                    arg,
                    percentile,
                } = &n.node
                else {
                    return n;
                };
                let ExprNode::Column { column } = &arg.node else {
                    return n;
                };
                if !rewritable(*function, arg) {
                    return n;
                }
                let Some(partitions) = fixed_only(*function, arg, &self.design, None) else {
                    return n;
                };
                if *function == AggregateFunction::Avg
                    && partitions.iter().all(|p| {
                        grouped(group_by, &self.design, p) || held(model, filters, &self.design, p)
                    })
                {
                    return n;
                }
                let mut dimensions: Vec<ColumnRef> = Vec::new();
                for (i, p) in partitions.iter().enumerate() {
                    let label = format!("{} (dimension {})", column.column, i + 1);
                    let d = self.column(p, &label, &[]);
                    if !dimensions.contains(&d) {
                        dimensions.push(d);
                    }
                }
                let once_per_mark =
                    self.options.deviation == Some(Deviation::FixedGrainOncePerMark);
                let iterate: Vec<ColumnRef> = dimensions
                    .iter()
                    .filter(|d| !once_per_mark && !group_by.contains(d))
                    .cloned()
                    .collect();
                let same = lods.iter().find(|l| {
                    l.dimensions == dimensions
                        && matches!(&l.realization, LodRealization::Column { column: c } if *c == *column)
                });
                let name = match same {
                    Some(l) => l.name.clone(),
                    None => {
                        let name = unique(
                            &format!("{} (per combination)", column.column),
                            |n| {
                                taken.contains(&n.to_ascii_lowercase()) || self.design.name_taken(n)
                            },
                            " ",
                        );
                        taken.insert(name.to_ascii_lowercase());
                        lods.push(LodValue {
                            name: name.clone(),
                            calc: instance.clone(),
                            kind: LodKind::Fixed,
                            dimensions,
                            iterate,
                            realization: LodRealization::Column {
                                column: column.clone(),
                            },
                        });
                        name
                    }
                };
                let value = TypedExpr {
                    value_type: arg.value_type,
                    nullable: arg.nullable,
                    node: ExprNode::Lod { name },
                };
                TypedExpr {
                    value_type: n.value_type,
                    nullable: n.nullable,
                    node: ExprNode::Aggregate {
                        function: *function,
                        arg: Box::new(value),
                        percentile: percentile.clone(),
                    },
                }
            });
        }
    }

    fn plan(&mut self) -> Option<QueryPlan> {
        if self.ws.disaggregated {
            self.block(
                b::DISAGGREGATED_VIEW.raise(),
                None,
                "aggregation is switched off: the view shows one mark per row of the data",
            );
        }
        self.check_grain();
        let panes = self.pane_grains();
        let panes = match panes {
            None => self.carried_as_layer(),
            some => some,
        };
        let dimensions = self.dimensions();
        let group_by = group_by(&dimensions);
        let mut filter_ids = self.filter_ids();
        let unpivot = self.unpivot(&filter_ids, panes.as_deref());
        if let Some(u) = &unpivot {
            filter_ids.retain(|id| *id != u.filter);
        }
        let layered = panes
            .as_ref()
            .is_some_and(|sets| sets.iter().any(|s| s.name.is_some()));
        if layered {
            filter_ids = self.without_names_filters(filter_ids);
        }
        let unused_names = unpivot.is_none() && !layered && !self.names_on_view();
        let mut unlisted = BTreeSet::new();
        if unused_names {
            (filter_ids, unlisted) = self.without_unused_names_filters(filter_ids);
        }
        let (filters, pending_measure_filters) = self.filters(&filter_ids);
        // Hidden members (filter rule 7) leave every value as it is: they only drop marks.
        let (hidden, mut filters): (Vec<QueryFilter>, Vec<QueryFilter>) = filters
            .into_iter()
            .partition(|f| f.stage == Stage::TableCalcFilter);
        self.lowering.dynamic_fixed = context_removes_rows(&filters);
        if self.lowering.dynamic_fixed {
            let early_windows = !self.lowering.fixed_windows.is_empty();
            let rows = self.context_rows(&filters);
            if self.context_rows.is_none() {
                self.lowering.context_rows = rows.clone().ok();
            }
            self.check_dynamic_fixed(&filters, early_windows, rows);
            if self.replan.is_some() {
                return None;
            }
        }
        let extra = unpivot
            .as_ref()
            .map_or_else(Vec::new, |u| u.additional_measures(&self.ws.measures));
        let mut measures = self.measures(&extra);
        measures.retain(|m| !unlisted.contains(&m.instance));
        // Sets at different grains (`pane_grains`); layer copies at one grain keep the rule
        // for a view of one grain, which does not list a sort measure here.
        let across = panes
            .as_deref()
            .filter(|sets| sets.iter().any(|s| s.dimensions != sets[0].dimensions));
        let sort_listed = match (panes.is_some(), across) {
            (false, _) => self.sort_measure_listed(),
            (true, None) => false,
            (true, Some(sets)) => self.sort_measure_listed_across(sets),
        };
        if self.sort_measures && sort_listed && (across.is_some() || unpivot.is_none()) {
            let before = measures.len();
            self.sort_measures(&mut measures);
            // Across grains, only the sort measures the sets were given (`pane_grains`).
            if let Some(sets) = across {
                let unfilled = self.options.deviation == Some(Deviation::SortMeasureUnfilled);
                let mut k = 0;
                measures.retain(|m| {
                    k += 1;
                    k <= before || unfilled || sets.iter().any(|s| s.measures.contains(&m.instance))
                });
            }
        }
        if dimensions.is_empty()
            && measures.is_empty()
            && self.ws.grain.dimensions.is_empty()
            && self.ws.measures.is_empty()
            && self.blockers.is_empty()
        {
            self.block(
                b::NOTHING_TO_QUERY.raise(),
                None,
                "the worksheet has neither dimensions nor measures",
            );
        }
        let shown = measures.len();
        if let Some(u) = &unpivot {
            self.check_carried(u, &measures);
        }
        let planned_filters = self.measure_filters(pending_measure_filters, &mut measures);
        let mut lods = self.lod_values(&group_by, &filters, &dimensions);
        self.check_top_n(&mut filters, &measures, &lods);
        // A measure planned only for a measure filter is not a column of the result. It is
        // told apart by its instance, which no shown measure shares (`measure_filters` reuses
        // the shown measure of the same instance), and never by its name.
        let filter_only: Vec<NodeId> = measures
            .get(shown..)
            .unwrap_or_default()
            .iter()
            .map(|m| m.instance.clone())
            .collect();
        let folded = unpivot.as_ref().map(Unpivot::folded);
        self.order_values(
            &dimensions,
            &mut measures,
            &filters,
            &OrderView {
                panes: panes.is_some(),
                folded: folded.as_deref(),
                measure_filtered: !planned_filters.is_empty(),
                hidden: !hidden.is_empty(),
            },
        );
        let Finished {
            mut measures,
            table_calcs,
            mut result,
        } = self.finish(
            &dimensions,
            measures,
            &mut lods,
            &filters,
            planned_filters.iter().any(|f| f.removes_marks()),
        );
        self.fixed_grain_values(&mut measures, &mut lods, &group_by, &filters);
        // A rank is grouped with the text it ranks: one value per member, no row added.
        let mut group_by = group_by;
        for rank in self.ranks.values() {
            if !group_by.contains(rank) {
                group_by.push(rank.clone());
            }
        }
        // A value computed with the text's grouping removed (a total, an EXCLUDE or a FIXED
        // value) removes its rank's as well: the rank alone still holds each cell to its member.
        for (id, rank) in &self.ranks {
            let Some(d) = dimensions.iter().find(|d| &d.instance == id) else {
                continue;
            };
            for lod in &mut lods {
                if let LodRealization::Query { remove, .. } = &mut lod.realization
                    && remove.contains(&d.column)
                    && !remove.contains(rank)
                {
                    remove.push(rank.clone());
                }
            }
        }
        let mut measure_filters: Vec<MeasureFilter> = Vec::new();
        let mut table_calc_filters: Vec<TableCalcFilter> = Vec::new();
        for f in planned_filters {
            match f.finish(&result) {
                Ok(FinishedFilter::Measure(f)) => measure_filters.push(f),
                Ok(FinishedFilter::TableCalc(f)) => table_calc_filters.push(f),
                Err(filter) => self.block(
                    b::MEASURE_FILTER.raise(),
                    Some(&filter),
                    "the filter's value is not a measure or table calculation of the query",
                ),
            }
        }
        for f in hidden {
            let computed = self
                .lowering
                .params
                .computed
                .iter()
                .any(|c| c.column == f.column);
            if !group_by.contains(&f.column) || computed {
                self.block(
                    b::TABLE_CALC_FILTER.raise(),
                    Some(&f.filter),
                    "hidden members of a column the query does not group by",
                );
                continue;
            }
            table_calc_filters.push(TableCalcFilter {
                filter: f.filter,
                calc: f.column.column.clone(),
                column: Some(f.column),
                predicate: f.predicate,
                interactive: f.interactive,
                origin: f.origin,
            });
        }
        result.retain(|r| !filter_only.contains(&r.instance));
        self.shown_parameters(&mut result);
        let result = match &unpivot {
            Some(u) => {
                // In a view of layers, a member that a layer draws other than through Measure
                // Values (on its axis or a marks card) keeps its own column, which that layer's
                // rows fill; at one grain, a member carried on every member's row keeps it as
                // well.
                let mut keep: BTreeSet<NodeId> = match panes.as_ref() {
                    Some(sets) if sets.iter().any(|s| s.values) => sets
                        .iter()
                        .flat_map(|s| s.measures.iter().cloned())
                        .collect(),
                    _ => BTreeSet::new(),
                };
                keep.extend(u.carried.iter().cloned());
                self.unpivot_result(u, result, &keep)
            }
            None => result,
        };
        let measure_names = unpivot
            .as_ref()
            .and_then(|u| self.planned_measure_names(u, &result));
        let has_measure_filter = measure_filters
            .iter()
            .any(|f| f.predicate != FilterPredicate::All);
        let grains = match &panes {
            Some(p) => self.grain_sets(
                p,
                &dimensions,
                super::grain::Calcs {
                    table_calcs: !table_calcs.is_empty(),
                    filters: !table_calc_filters.is_empty(),
                },
                has_measure_filter,
                &lods,
                &result,
            ),
            None => Vec::new(),
        };
        let mut result = result;
        if !grains.is_empty() && !self.ranks.is_empty() {
            // Each grain is grouped by its own columns, which a rank is not one of.
            group_by.retain(|c| !self.ranks.values().any(|r| r == c));
            self.block(
                b::TABLE_CALC_TEXT_ORDER.member("panes"),
                None,
                "a table calculation runs along text over panes at different grains, which a \
                 rank column does not order yet",
            );
        }
        if !grains.is_empty() && table_calcs.iter().any(|c| !c.completed.is_empty()) {
            self.block(
                b::DOMAIN_COMPLETION.raise(),
                None,
                "a table calculation that depends on positions runs over a completed domain \
                 over panes at different grains, where the query does not check that the \
                 completion adds no row",
            );
        }
        if !grains.is_empty() {
            if layered && let Some(names) = self.names_without_values() {
                self.names_column(&names, &mut result);
            }
            result.push(self.grain_column(&result));
        }
        let full_ranges = self.full_ranges(&dimensions, panes.is_some());
        let obstacle = if unpivot.is_some() {
            Some(Obstacle::Blocks("Measure Names"))
        } else if panes.is_some() {
            Some(Obstacle::Blocks("layers or panes at different grains"))
        } else if !table_calcs.is_empty()
            || table_calc_filters
                .iter()
                .any(|f| f.predicate != FilterPredicate::All)
            || has_measure_filter
            || measure_filters.iter().any(|f| f.input.is_some())
            || !self.lowering.params.computed.is_empty()
            || !full_ranges.is_empty()
        {
            Some(Obstacle::Guarded)
        } else {
            None
        };
        let padding = self.padded_along(&dimensions, &group_by, obstacle);

        // Each engine must have a verified form for everything it is given.
        let text_ranks = self.text_extremes(&measures, &lods);
        self.check_engines(&measures, &lods, &table_calcs, &result);
        self.check_computed_dimensions(&lods, &table_calcs, !grains.is_empty());

        if self.options.deviation == Some(Deviation::IgnoreDimensionFilters) {
            filters.retain(|f: &QueryFilter| f.stage != Stage::DimensionFilter);
            for lod in &mut lods {
                if let LodRealization::Query {
                    reapply,
                    remove_where_filtered,
                    ..
                } = &mut lod.realization
                {
                    reapply.clear();
                    remove_where_filtered.retain(|id| filters.iter().any(|f| &f.filter == id));
                }
            }
        }
        let rule = if self.options.deviation == Some(Deviation::ExistenceFromMeasures) {
            ExistenceRule::Measures
        } else {
            ExistenceRule::Rows
        };
        let mut plan = QueryPlan {
            table: self.design.table.clone(),
            group_by,
            computed_dimensions: std::mem::take(&mut self.lowering.params.computed),
            computed_filters: super::param_dimensions::used_computed_filters(
                std::mem::take(&mut self.lowering.params.computed_filters),
                &filters,
            ),
            filters,
            measure_filters,
            measure_names,
            lods,
            measures,
            table_calcs,
            manual_ranks: self.manual_ranks.values().cloned().collect(),
            table_calc_filters,
            full_ranges,
            padded_along: padding.padded,
            dense_along: padding.dense,
            row_existence: RowExistence {
                rule,
                column: ROWS_COLUMN.to_owned(),
            },
            grains,
            result,
            sets: Vec::new(),
            text_ranks,
            undecided_extremes: Vec::new(),
            order_values: self.order_values.clone(),
        };
        self.geometry_per_mark(&mut plan);
        self.coordinates_per_layer(&mut plan);
        self.points_per_layer(&mut plan);
        plan.undecided_extremes = self.undecided_extremes(&plan);
        Some(plan)
    }

    /// Every column instance the worksheet uses, by id.
    pub(super) fn view_instances(&self) -> Vec<&'a ColumnInstance> {
        let mut ids: BTreeSet<&NodeId> = BTreeSet::new();
        for usage in &self.ws.usages {
            if let Some(id) = &usage.field.instance {
                ids.insert(id);
            }
        }
        ids.into_iter()
            .filter_map(|id| self.model.instance(id))
            .collect()
    }
}

/// The instance's field id in an oracle capture: `[data source].[instance name]`, with a `]` in
/// the data source's name doubled as Tableau writes it (the instance name keeps its own escaping).
pub(super) fn oracle_field(instance: &ColumnInstance) -> String {
    format!(
        "[{}].[{}]",
        instance.datasource.replace(']', "]]"),
        unbracket(&instance.name)
    )
}

/// The name map with `datasource` bound to the one staged table `relation` and its columns.
pub(super) fn restrict(
    names: &NameMap,
    datasource: &str,
    binding: &SourceBinding,
    relation: &str,
) -> NameMap {
    let mut binding = binding.clone();
    binding.tables.retain(|t| t.relation == relation);
    binding.fields.retain(|_, c| c.relation == relation);
    let mut names = names.clone();
    names.sources.insert(datasource.to_owned(), binding);
    names
}

/// Whether every value of a query is a constant (rule M1): no measure, level-of-detail value or
/// table calculation aggregates over rows, so the table it is planned against decides only
/// whether its groups exist.
fn reads_no_row_count(query: &QueryPlan) -> bool {
    query
        .measures
        .iter()
        .all(|m| crate::expr::reads_no_row(&m.expr))
        && query.lods.is_empty()
        && query.table_calcs.is_empty()
}

/// Rule M3 (`docs/spikes/data-model.md`): the aggregations of a query, and of its design's
/// FIXED windows, that depend on the number of rows (`SUM`, `COUNT`, `COUNTD`, the deviations)
/// of a value that reads no field: a literal or a parameter, directly or through a derived
/// column that holds one. Those rule M1 folds are not among them, nor a `SUM` of such a value
/// that M3 folds once per mark, nor the count of a logical table's rows (rule R2.10): a count of
/// the constant 1 over the table it counts, as a measure or as the total a quick table
/// calculation divides by. `violated` lets the deliberate violation's `SUM`
/// of a literal column through, for the value gate.
fn counted_constants<'d>(
    model: &SemanticModel,
    query: &'d QueryPlan,
    design: &'d Design,
    violated: bool,
) -> BTreeSet<&'static str> {
    // Whether `arg` reads no field: directly, or as a derived column holding such a value.
    let constant = |arg: &TypedExpr| -> Option<bool> {
        if crate::expr::reads_no_row(arg) {
            return Some(true);
        }
        let ExprNode::Column { column } = &arg.node else {
            return None;
        };
        design
            .columns
            .iter()
            .filter(|_| column.table == design.table)
            .find(|c| c.name == column.column)
            .and_then(|c| match &c.definition {
                ColumnDefinition::Derived { expr } if crate::expr::reads_no_row(expr) => {
                    Some(false)
                }
                _ => None,
            })
    };
    let mut out = BTreeSet::new();
    // The derived columns this query reaches, directly or through another derived column: the
    // design is shared by the worksheets of the source, and another worksheet's column is not
    // this one's concern.
    let mut reached = BTreeSet::new();
    let mut pending: Vec<&'d str> = query
        .group_by
        .iter()
        .chain(query.filters.iter().map(|f| &f.column))
        .filter(|c| c.table == design.table)
        .map(|c| c.column.as_str())
        .collect();
    let mut visit = |e: &TypedExpr, pending: &mut Vec<&'d str>| {
        if let ExprNode::Column { column } = &e.node
            && column.table == design.table
            && let Some(c) = design.columns.iter().find(|c| c.name == column.column)
        {
            pending.push(c.name.as_str());
        }
        // An aggregate's `SUM` of literals folds once per mark (rule M3), or is kept over rows
        // on purpose by the deliberate violation; a FIXED window's does not fold.
        let (function, arg, window) = match &e.node {
            ExprNode::Aggregate { function, arg, .. } => (*function, arg, false),
            ExprNode::Window { function, arg, .. } => (*function, arg, true),
            _ => return,
        };
        let Some(direct) = constant(arg) else {
            return;
        };
        let folds = super::measures::folds_constant(function, false)
            || (!window && matches!(function, AggregateFunction::Sum) && (direct || violated));
        if !folds {
            out.insert(super::measures::aggregate_name(function));
        }
    };
    let table_count = |instance: &NodeId| {
        model
            .instance(instance)
            .and_then(|i| i.field.as_ref())
            .and_then(|f| model.field(f))
            .is_some_and(|f| f.kind == FieldKind::TableCount)
    };
    let mut roots: Vec<&TypedExpr> = query
        .measures
        .iter()
        .filter(|m| !table_count(&m.instance))
        .map(|m| &m.expr)
        .collect();
    for lod in &query.lods {
        match &lod.realization {
            // A total of the count of a logical table's rows (a percent of total, say) counts
            // the same rows with the addressing removed: rule R2.10, as for the measure.
            LodRealization::Query { .. } if table_count(&lod.calc) => {}
            LodRealization::Query { body, .. } => roots.push(body),
            // A FIXED value held in a model column: its definition is the window to check.
            LodRealization::Column { column } if column.table == design.table => {
                pending.push(column.column.as_str());
            }
            _ => {}
        }
    }
    roots.extend(query.table_calcs.iter().filter_map(|c| c.expr.as_ref()));
    for root in roots {
        crate::functions::visit(root, &mut |e| visit(e, &mut pending));
    }
    while let Some(name) = pending.pop() {
        if !reached.insert(name) {
            continue;
        }
        if let Some(ColumnDefinition::Derived { expr }) = design
            .columns
            .iter()
            .find(|c| c.name == name)
            .map(|c| &c.definition)
        {
            crate::functions::visit(expr, &mut |e| visit(e, &mut pending));
        }
    }
    out
}

/// The aggregations of a query that depend on how many rows hold a value (`SUM`, `AVG`,
/// `COUNT`, `MEDIAN`, the deviations), of a row-level value that reads fields only through
/// FIXED values (windows), directly or through derived columns: an expression such as
/// `{FIXED [d] : SUM(x)} / {FIXED : SUM(x)}`. Tableau evaluates such a value at the grain of the
/// FIXED values, once per combination of their dimensions (a public workbook shows `SUM` of
/// that ratio as the ratio, where a sum over rows multiplies it by the rows of the mark). Rule
/// L9 ([`Sheet::fixed_grain_values`]) takes `SUM`, `COUNT` and `AVG` of a model column in a
/// measure at that grain; what is left here blocks by name: `MEDIAN`, the deviations and the
/// variances (no form over combinations is proven), an aggregate of an expression that is not
/// one model column, and any such aggregate in a table calculation's expression or in a value
/// computed in the query (a total, an INCLUDE or EXCLUDE body). `AVG` and `MEDIAN` weigh each
/// combination by its rows, which changes nothing when each mark holds one combination: every
/// dimension of the FIXED values is grouped by the query or held to one member by its filters
/// in every state (rule L8, [`held`]), so they pass then in their plain form. A value that also
/// reads a field outside every FIXED value is row-level (rules L5 and L7), and `MIN`, `MAX`,
/// `ATTR` and `COUNTD` do not depend on how many rows hold a value. Under the deviation
/// [`Deviation::FixedGrainOverRows`] the aggregates rule L9 would take are let through as they
/// are, over rows.
fn fixed_grain_aggregates(
    model: &SemanticModel,
    query: &QueryPlan,
    design: &Design,
    deviation: Option<Deviation>,
) -> BTreeSet<&'static str> {
    // Where an aggregate sits: a measure, a table calculation, or a value computed in the
    // query, which is not at the view's grain (rule L8 does not apply there).
    #[derive(Clone, Copy, PartialEq)]
    enum Root {
        Measure,
        TableCalc,
        QueryValue,
    }
    let mut roots: Vec<(&TypedExpr, Root)> = query
        .measures
        .iter()
        .filter(|m| !is_table_count(model, &m.instance))
        .map(|m| (&m.expr, Root::Measure))
        .collect();
    for lod in &query.lods {
        if let LodRealization::Query { body, .. } = &lod.realization
            && !is_table_count(model, &lod.calc)
        {
            roots.push((body, Root::QueryValue));
        }
    }
    roots.extend(
        query
            .table_calcs
            .iter()
            .filter_map(|c| c.expr.as_ref())
            .map(|e| (e, Root::TableCalc)),
    );
    let over_rows = deviation == Some(Deviation::FixedGrainOverRows);
    let mut out = BTreeSet::new();
    for (root, at) in roots {
        crate::functions::visit(root, &mut |e| {
            let ExprNode::Aggregate {
                function,
                arg,
                percentile,
                ..
            } = &e.node
            else {
                return;
            };
            let Some(partitions) = fixed_only(*function, arg, design, None) else {
                return;
            };
            if over_rows && at == Root::Measure && rewritable(*function, arg) {
                return;
            }
            let weighted = matches!(function, AggregateFunction::Avg | AggregateFunction::Median);
            let one_per_mark = partitions.iter().all(|p| {
                grouped(&query.group_by, design, p) || held(model, &query.filters, design, p)
            });
            if !(weighted && one_per_mark && at != Root::QueryValue) {
                out.insert(super::measures::aggregate_label(
                    *function,
                    percentile.as_deref(),
                ));
            }
        });
    }
    out
}

/// Whether the measure `instance` is the count of a logical table's rows.
fn is_table_count(model: &SemanticModel, instance: &NodeId) -> bool {
    model
        .instance(instance)
        .and_then(|i| i.field.as_ref())
        .and_then(|f| model.field(f))
        .is_some_and(|f| f.kind == FieldKind::TableCount)
}

/// Whether rule L9 takes an aggregate of a value read only through FIXED values at their
/// grain: `SUM`, `COUNT` or `AVG` of one model column.
fn rewritable(function: AggregateFunction, arg: &TypedExpr) -> bool {
    matches!(
        function,
        AggregateFunction::Sum | AggregateFunction::Count | AggregateFunction::Avg
    ) && matches!(arg.node, ExprNode::Column { .. })
}

/// The dimensions of the FIXED values `arg` reads, when `function` depends on how many rows
/// hold a value and `arg`, followed through derived columns, reads at least one FIXED value
/// and no field outside one; the staged expressions, in reading order (possibly repeated).
pub(super) fn fixed_only(
    function: AggregateFunction,
    arg: &TypedExpr,
    design: &Design,
    transparent: Option<&TypedExpr>,
) -> Option<Vec<TypedExpr>> {
    if !crate::sql::row_count_sensitive(function) {
        return None;
    }
    let mut reads = GrainReads {
        transparent: transparent.cloned(),
        ..Default::default()
    };
    grain_reads(arg, design, &mut reads, 0);
    (reads.window && !reads.row).then_some(reads.partitions)
}

/// Whether the query groups by the model column that copies `partition`, a staged column that
/// is a dimension of a FIXED value.
fn grouped(group_by: &[ColumnRef], design: &Design, partition: &TypedExpr) -> bool {
    group_by.iter().any(|c| copies(design, c, partition))
}

/// Whether a filter of the query holds the model column that copies `partition` to one member
/// in every state a viewer can set (rule L8): a member filter of one value that no viewer,
/// parameter, action or clock changes, or one set only by controls that each take one member
/// and offer no "(All)" ([`FilterDrivers::one_member`]). A filter a parameter sets to its value
/// (rule P5), a clock's member, an action's selection and a control of several values are not
/// shown, and do not hold it.
///
/// [`FilterDrivers::one_member`]: rfm_ir::semantic::FilterDrivers::one_member
fn held(
    model: &SemanticModel,
    filters: &[QueryFilter],
    design: &Design,
    partition: &TypedExpr,
) -> bool {
    filters.iter().any(|f| {
        let one = matches!(&f.predicate, FilterPredicate::In { values, ranges } if values.len() == 1 && ranges.is_empty());
        let fixed = f.parameter.is_none() && f.computed.is_none();
        let state = match &f.input {
            None => matches!(f.origin, FilterOrigin::Workbook | FilterOrigin::Scenario),
            Some(input) => {
                matches!(f.origin, FilterOrigin::Control)
                    && input.shape == FilterShape::Members
                    && input.id.starts_with("control:")
                    && {
                        let mut setters = model.filters.iter().filter(|other| {
                            other.drivers.control && super::filters::could_set(other, &input.id)
                        });
                        let first = setters.next();
                        first.is_some_and(|s| s.drivers.one_member)
                            && setters.all(|s| s.drivers.one_member)
                    }
            }
        };
        one && fixed && state && copies(design, &f.column, partition)
    })
}

/// Whether `column` is the model column that copies the staged column `partition`.
fn copies(design: &Design, column: &ColumnRef, partition: &TypedExpr) -> bool {
    let ExprNode::Source { column: staged } = &partition.node else {
        return false;
    };
    column.table == design.table
        && design
            .columns
            .iter()
            .find(|d| d.name == column.column)
            .is_some_and(|d| match &d.definition {
                ColumnDefinition::Copy { column } => column == staged,
                ColumnDefinition::Derived { expr } => {
                    matches!(&expr.node, ExprNode::Source { column } if column == staged)
                }
                _ => false,
            })
}

/// What a row-level value reads: a FIXED value (a window, with its dimensions), or a field
/// outside every window.
#[derive(Default)]
struct GrainReads {
    window: bool,
    row: bool,
    partitions: Vec<TypedExpr>,
    transparent: Option<TypedExpr>,
}

fn grain_reads(e: &TypedExpr, design: &Design, reads: &mut GrainReads, depth: usize) {
    match &e.node {
        ExprNode::Window { partition_by, .. } => {
            reads.window = true;
            reads.partitions.extend(partition_by.iter().cloned());
        }
        ExprNode::Source { .. } | ExprNode::Aggregate { .. } | ExprNode::Cell { .. } => {
            reads.row = true;
        }
        ExprNode::Column { column } => {
            let derived = design
                .columns
                .iter()
                .filter(|_| column.table == design.table && depth < 32)
                .find(|c| c.name == column.column)
                .and_then(|c| match &c.definition {
                    ColumnDefinition::Derived { expr } => Some(expr),
                    _ => None,
                });
            match derived {
                Some(expr) => grain_reads(expr, design, reads, depth + 1),
                None => reads.row = true,
            }
        }
        ExprNode::Literal { .. } | ExprNode::Lod { .. } | ExprNode::Parameter { .. } => {}
        ExprNode::Unary { operand, .. } => grain_reads(operand, design, reads, depth),
        ExprNode::Binary { left, right, .. } => {
            grain_reads(left, design, reads, depth);
            grain_reads(right, design, reads, depth);
        }
        ExprNode::If {
            branches,
            otherwise,
        } => {
            for branch in branches {
                // L7 restricts a FIXED value to the context rows without changing its grain.
                if otherwise.is_none() && reads.transparent.as_ref() == Some(&branch.when) {
                    grain_reads(&branch.then, design, reads, depth);
                    continue;
                }
                grain_reads(&branch.when, design, reads, depth);
                grain_reads(&branch.then, design, reads, depth);
            }
            if let Some(o) = otherwise {
                grain_reads(o, design, reads, depth);
            }
        }
        ExprNode::Call { args, .. } => {
            for a in args {
                grain_reads(a, design, reads, depth);
            }
        }
    }
}

/// The comparisons (`=`, `<>`, `<`, `<=`, `>`, `>=`) of a query's measures and table
/// calculations whose compared values hold, between them, a real sum (or mean, deviation or
/// variance) that the query computes in DAX and one that the derive step stages in Spark (a
/// FIXED value in a derived column), by operator. Only what flows into a compared number
/// counts: the two engines may meet in one operand (`SUM(a) - SUM({FIXED : SUM(a)}) > 0`), but
/// a value that only decides an `IF`'s branch, or is the operand of a comparison, `AND`, `OR` or
/// `NOT` nested in an operand, does not reach the number; such a nested comparison is checked
/// as its own (a staged sum compared with a parameter in a row condition is one engine). The
/// two engines add the same doubles in another order:
/// a public workbook compares a state's `SUM` with `{FIXED : MAX({FIXED [state] : SUM})}`,
/// Tableau shows them equal, and the two sums differ by 8 units in the last place on Fabric, so
/// the comparison is false. Whether Tableau's `=` is exact or within a tolerance is not
/// observed (both paths run in one engine there), so such a comparison blocks by name until a
/// capture decides it. Integer sums are exact on both paths; `MIN`, `MAX`, `MEDIAN` and the
/// counts pick or count values and do not round.
fn cross_engine_comparisons(query: &QueryPlan, design: &Design) -> BTreeSet<&'static str> {
    let mut roots: Vec<&TypedExpr> = query.measures.iter().map(|m| &m.expr).collect();
    roots.extend(query.table_calcs.iter().filter_map(|c| c.expr.as_ref()));
    let mut out = BTreeSet::new();
    for root in roots {
        crate::functions::visit(root, &mut |e| {
            let ExprNode::Binary { op, left, right } = &e.node else {
                return;
            };
            let Some(symbol) = comparison_symbol(*op) else {
                return;
            };
            let mut sums = EngineSums::default();
            compared_sums(symbol, left, right, query, design, &mut sums, 0);
            out.append(&mut sums.mixed);
        });
    }
    out
}

/// The comparison operator `op` is, by its symbol.
fn comparison_symbol(op: BinaryOperator) -> Option<&'static str> {
    Some(match op {
        BinaryOperator::Eq => "=",
        BinaryOperator::Ne => "<>",
        BinaryOperator::Lt => "<",
        BinaryOperator::Le => "<=",
        BinaryOperator::Gt => ">",
        BinaryOperator::Ge => ">=",
        _ => return None,
    })
}

/// Checks the comparison `left symbol right` as its own: records `symbol` in `sums.mixed`
/// when its compared values hold rounded sums of both engines, with what its operands' nested
/// comparisons record. Its own sums do not flow into `sums`: a comparison yields a boolean.
fn compared_sums(
    symbol: &'static str,
    left: &TypedExpr,
    right: &TypedExpr,
    query: &QueryPlan,
    design: &Design,
    sums: &mut EngineSums,
    depth: usize,
) {
    let mut own = EngineSums::default();
    engine_sums(left, query, design, &mut own, depth);
    engine_sums(right, query, design, &mut own, depth);
    if own.dax && own.spark {
        sums.mixed.insert(symbol);
    }
    sums.mixed.append(&mut own.mixed);
}

/// Walks a boolean `e` (an `IF`'s condition, an operand of `AND`, `OR` or `NOT`) for its
/// nested comparisons: its sums do not flow into a compared number.
fn condition_sums(
    e: &TypedExpr,
    query: &QueryPlan,
    design: &Design,
    sums: &mut EngineSums,
    depth: usize,
) {
    let mut own = EngineSums::default();
    engine_sums(e, query, design, &mut own, depth);
    sums.mixed.append(&mut own.mixed);
}

/// Where a value holds a rounded real sum: computed by the query (DAX), or staged by the
/// derive step (Spark); and the comparisons nested in it that meet both, by operator.
#[derive(Default)]
struct EngineSums {
    dax: bool,
    spark: bool,
    mixed: BTreeSet<&'static str>,
}

/// Whether an aggregation of `arg` rounds differently with the order of its terms: a sum or a
/// mean of reals, or a deviation or variance of any number.
fn rounds_by_order(function: AggregateFunction, arg: &TypedExpr) -> bool {
    match function {
        AggregateFunction::Sum | AggregateFunction::Avg => arg.value_type == ScalarType::Real,
        AggregateFunction::Stdev
        | AggregateFunction::StdevP
        | AggregateFunction::Var
        | AggregateFunction::VarP => true,
        _ => false,
    }
}

fn engine_sums(
    e: &TypedExpr,
    query: &QueryPlan,
    design: &Design,
    sums: &mut EngineSums,
    depth: usize,
) {
    if depth >= 32 {
        return;
    }
    match &e.node {
        ExprNode::Window { function, arg, .. } => {
            sums.spark |= rounds_by_order(*function, arg);
            let mut inner = EngineSums::default();
            engine_sums(arg, query, design, &mut inner, depth + 1);
            sums.spark |= inner.spark || inner.dax;
        }
        ExprNode::Aggregate { function, arg, .. } => {
            if rounds_by_order(*function, arg) {
                let mut reads = GrainReads::default();
                grain_reads(arg, design, &mut reads, 0);
                sums.dax |= reads.row;
            }
            engine_sums(arg, query, design, sums, depth + 1);
        }
        ExprNode::Column { column } => {
            let derived = design
                .columns
                .iter()
                .filter(|_| column.table == design.table)
                .find(|c| c.name == column.column)
                .and_then(|c| match &c.definition {
                    ColumnDefinition::Derived { expr } => Some(expr),
                    _ => None,
                });
            if let Some(expr) = derived {
                let mut inner = EngineSums::default();
                engine_sums(expr, query, design, &mut inner, depth + 1);
                sums.spark |= inner.spark || inner.dax;
            }
        }
        ExprNode::Lod { name } => {
            match query
                .lods
                .iter()
                .find(|l| &l.name == name)
                .map(|l| &l.realization)
            {
                Some(LodRealization::Column { column }) => {
                    let staged = TypedExpr {
                        node: ExprNode::Column {
                            column: column.clone(),
                        },
                        ..e.clone()
                    };
                    engine_sums(&staged, query, design, sums, depth + 1);
                }
                Some(LodRealization::Query { body, .. }) => {
                    engine_sums(body, query, design, sums, depth + 1);
                }
                _ => {}
            }
        }
        ExprNode::Cell { name } => {
            let measure = query
                .measures
                .iter()
                .find(|m| &m.name == name)
                .map(|m| &m.expr);
            let calc = query
                .table_calcs
                .iter()
                .find(|c| &c.name == name)
                .and_then(|c| c.expr.as_ref());
            if let Some(expr) = measure.or(calc) {
                engine_sums(expr, query, design, sums, depth + 1);
            }
        }
        ExprNode::Source { .. } | ExprNode::Literal { .. } | ExprNode::Parameter { .. } => {}
        ExprNode::Unary {
            op: UnaryOperator::Not,
            operand,
        } => condition_sums(operand, query, design, sums, depth),
        ExprNode::Unary { operand, .. } => engine_sums(operand, query, design, sums, depth),
        ExprNode::Binary { op, left, right } => {
            if let Some(symbol) = comparison_symbol(*op) {
                compared_sums(symbol, left, right, query, design, sums, depth);
            } else if matches!(op, BinaryOperator::And | BinaryOperator::Or) {
                condition_sums(left, query, design, sums, depth);
                condition_sums(right, query, design, sums, depth);
            } else {
                engine_sums(left, query, design, sums, depth);
                engine_sums(right, query, design, sums, depth);
            }
        }
        ExprNode::If {
            branches,
            otherwise,
        } => {
            for branch in branches {
                condition_sums(&branch.when, query, design, sums, depth);
                engine_sums(&branch.then, query, design, sums, depth);
            }
            if let Some(o) = otherwise {
                engine_sums(o, query, design, sums, depth);
            }
        }
        ExprNode::Call { args, .. } => {
            for a in args {
                engine_sums(a, query, design, sums, depth);
            }
        }
    }
}

/// The root of a data source's relationship tree: the first logical table that is not the
/// second end point of a relationship. Which table Tableau counts for a worksheet that reads
/// none is not established (`docs/spikes/data-model.md`, rule M2); every table of the samples
/// has rows, where the choice cannot change a result.
fn root_relation(binding: &SourceBinding) -> Option<&str> {
    binding.root.as_deref()
}

/// The name map with `datasource` bound as if all its columns were in its first table.
pub(super) fn one_table(names: &NameMap, datasource: &str, binding: &SourceBinding) -> NameMap {
    let mut binding = binding.clone();
    binding.tables.truncate(1);
    if let Some(first) = binding.tables.first() {
        let relation = first.relation.clone();
        for column in binding.fields.values_mut() {
            column.relation.clone_from(&relation);
        }
    }
    let mut names = names.clone();
    names.sources.insert(datasource.to_owned(), binding);
    names
}
