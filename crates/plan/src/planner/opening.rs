//! Opening queries: the value a parameter opens on when Tableau reads it from a field
//! (`default-value-field`, the `parameter:fieldDefault` note), read by the app from the model
//! when it loads ([`OpeningQuery`]).
//!
//! The saved document holds the value the parameter had when the workbook was saved, not the
//! one Tableau opens it on. Where the field is one value over its whole data source (a FIXED
//! with no dimension, a level-of-detail expression of the whole table, or a constant) that
//! reads no parameter, clock or viewer ([`crate::expr::opening_field`]), the plan reads that
//! value with a query: the field placed alone on the rows of a worksheet of its own, planned by
//! the worksheet rules, under the data source's filters and no other. The query must be one
//! group-by column and nothing else, its text one that can be emitted, and its type the
//! parameter's (or a widening of it: an integer to a real, a date to a date-time); otherwise the
//! parameter has no opening and every worksheet that reads it is blocked
//! (`parameter:fieldDefault`), as is every worksheet that reads a parameter whose field has any
//! other shape.
//!
//! The field may nest a FIXED with no dimension in another, under MIN, MAX or ATTR of one
//! argument. Only in the opening worksheet ([`crate::expr::Lowering::opening`]), such an outer
//! level whose argument is one value over the whole table is lowered as that argument, the inner
//! level as a window over the whole table: the extreme of one value is that value. The query
//! then groups by a derived column, as for the simple shape.
//!
//! The worksheets are planned under the state given, in which the parameter has a value: the
//! one saved, or the one a run gives it (Tableau's opening value, or a scenario's). The opening
//! is planned twice: first against no design, to learn whether it plans before any reader keeps
//! its designs, and last against the designs of every worksheet, so that its columns rename
//! none of theirs. The deliberate violation [`Deviation::OpenOnSavedValue`] emits no opening.
//!
//! A field [`crate::expr::opening_field`] refuses blocks while each worksheet is lowered, as any
//! blocker does (a filter an action adds that reads the parameter is then left unserved, not
//! the worksheet). One it accepts whose query then does not plan blocks every planned worksheet
//! that reads the parameter afterwards, whatever reads it there; the shapes the check accepts
//! are kept to those whose query plans, so that this is rare.

use std::collections::{BTreeMap, BTreeSet};

use rfm_ir::plan::{OpeningQuery, ResultSource, ScalarType, WorksheetPlan};
use rfm_ir::semantic::{
    CalcStage, ColumnInstance, FilterScope, Grain, GrandTotals, INSTANCE, InstanceDerivation,
    PaneGrain, ParameterInfo, Place, ResolvedField, SemanticModel, Usage, ViewRole, Visibility,
    WorksheetSemantics,
};
use rfm_ir::workbook::FieldRef;
use rfm_ir::{NodeId, NodeKind};

use super::design::Design;
use super::options::{Deviation, Experiments, PlanOptions};
use super::worksheet::{Designs, plan_sheet};
use crate::blockers as b;
use crate::expr::{field_default_message, opening_field, scalar_type};
use crate::names::NameMap;

/// The kind of the worksheet an opening query is planned as: `opening:<parameter>`.
pub(super) const OPENING: NodeKind = NodeKind::new("opening");

/// An opening query planned, with the designs it reads.
pub(super) struct Planned {
    pub(super) query: OpeningQuery,
    pub(super) designs: Vec<Design>,
}

/// The parameters whose readers plan only with an opening query: those with a value field
/// [`opening_field`] accepts, sorted by field id. None under [`Deviation::OpenOnSavedValue`],
/// whose readers plan under the value given and open on it.
pub(super) fn openable<'m>(
    model: &'m SemanticModel,
    options: &PlanOptions,
) -> Vec<&'m ParameterInfo> {
    if options.deviation == Some(Deviation::OpenOnSavedValue) {
        return Vec::new();
    }
    model
        .parameters
        .iter()
        .filter(|p| p.value_field.is_some() && opening_field(model, p).is_ok())
        .collect()
}

/// The opening query of `info`, planned against `designs`; otherwise why there is none, in
/// words.
///
/// # Errors
///
/// Why the field's value cannot be read with a query of one value.
pub(super) fn plan(
    model: &SemanticModel,
    names: &NameMap,
    options: &PlanOptions,
    experiments: &Experiments,
    info: &ParameterInfo,
    designs: &Designs,
) -> Result<Planned, String> {
    let field = opening_field(model, info).map_err(str::to_owned)?;
    let (model, ws) = with_opening_sheet(model, info, field);
    let outcome = plan_sheet(&model, names, options, experiments, &ws, designs);
    if let Some(blocker) = outcome.plan.blockers.first() {
        return Err(format!(
            "the query of the field's value is blocked ({}: {})",
            blocker.construct, blocker.message
        ));
    }
    let Some(query) = outcome.plan.query else {
        return Err("the query of the field's value is not planned".to_owned());
    };
    let alone = query.group_by.len() == 1
        && query.measures.is_empty()
        && query.filters.is_empty()
        && query.measure_filters.is_empty()
        && query.table_calcs.is_empty()
        && query.table_calc_filters.is_empty()
        && query.grains.is_empty();
    let column = query
        .result
        .iter()
        .find(|r| matches!(r.source, ResultSource::GroupBy { .. }));
    let Some(column) = column.filter(|_| alone) else {
        return Err(
            "the query of the field's value is not one column grouped alone over its table"
                .to_owned(),
        );
    };
    let target = info.datatype.as_ref().and_then(scalar_type);
    if !target.is_some_and(|t| widens(column.value_type, t)) {
        return Err(format!(
            "the field's value is of type {:?}, which is not the parameter's",
            column.value_type
        ));
    }
    let column = column.name.clone();
    if let Err(error) = crate::dax::query(&query) {
        return Err(format!(
            "the query of the field's value cannot be emitted ({error})"
        ));
    }
    Ok(Planned {
        query: OpeningQuery {
            plan: query,
            column,
        },
        designs: outcome.designs,
    })
}

/// Whether a value of type `from` is a value of type `to` as it is: the same type, an integer
/// as a real, a date as a date-time at midnight.
fn widens(from: ScalarType, to: ScalarType) -> bool {
    from == to
        || matches!(
            (from, to),
            (ScalarType::Integer, ScalarType::Real) | (ScalarType::Date, ScalarType::DateTime)
        )
}

/// `model` with a worksheet of its own for `info`'s opening: `field` alone on its rows, as a
/// discrete dimension, under the extract and data source filters of its data source.
fn with_opening_sheet(
    model: &SemanticModel,
    info: &ParameterInfo,
    field: &rfm_ir::semantic::Field,
) -> (SemanticModel, WorksheetSemantics) {
    let ws_id = NodeId::root(OPENING, info.field.as_str());
    let instance_id = ws_id
        .child(INSTANCE, &field.datasource)
        .child(INSTANCE, &field.name);
    let instance = ColumnInstance {
        id: instance_id.clone(),
        worksheet: Some(ws_id.clone()),
        datasource: field.datasource.clone(),
        name: field.name.clone(),
        declared: false,
        source: None,
        field: Some(field.id.clone()),
        derivation: InstanceDerivation::None,
        continuous: Some(false),
        role: ViewRole::Dimension,
        table_calcs: Vec::new(),
        forecast: None,
        total_using: None,
    };
    let filters: Vec<NodeId> = model
        .filters
        .iter()
        .filter(|f| match &f.scope {
            FilterScope::Extract { datasource } | FilterScope::DataSource { datasource } => {
                *datasource == field.datasource
            }
            FilterScope::Worksheet { .. } => false,
        })
        .map(|f| f.id.clone())
        .collect();
    let mut reaches: BTreeSet<NodeId> = BTreeSet::new();
    let mut reach = |id: &NodeId| {
        reaches.insert(id.clone());
        if let Some(calc) = model.field(id).and_then(|f| f.calc.as_ref()) {
            let t = &calc.dependencies.transitive;
            reaches.extend(t.fields.iter().chain(&t.calcs).cloned());
        }
    };
    reach(&field.id);
    for id in model
        .filters
        .iter()
        .filter(|f| filters.contains(&f.id))
        .filter_map(|f| f.field.field.as_ref())
    {
        reach(id);
    }
    let calcs: Vec<CalcStage> = reaches
        .iter()
        .filter_map(|id| {
            let calc = model.field(id)?.calc.as_ref()?;
            Some(CalcStage {
                calc: id.clone(),
                stage: calc.stage,
            })
        })
        .collect();
    let ws = WorksheetSemantics {
        id: ws_id.clone(),
        name: info.caption.clone().unwrap_or_else(|| info.name.clone()),
        visibility: Visibility {
            visible: true,
            ..Visibility::default()
        },
        datasources: vec![field.datasource.clone()],
        usages: vec![Usage {
            place: Place::Rows,
            field: ResolvedField {
                reference: FieldRef::new(Some(&field.datasource), &field.name),
                instance: Some(instance_id.clone()),
                field: Some(field.id.clone()),
            },
        }],
        grain: Grain {
            dimensions: vec![instance_id.clone()],
            panes: vec![PaneGrain {
                pane: 0,
                dimensions: vec![instance_id],
                mark: None,
                unstacked: false,
            }],
            complete: true,
            folded: false,
        },
        measures: Vec::new(),
        filters,
        calcs,
        reaches: reaches.into_iter().collect(),
        grand_totals: GrandTotals::default(),
        sorts: Vec::new(),
        disaggregated: false,
        show_empty: false,
        crossed_headers: false,
    };
    let mut model = model.clone();
    let at = model.instances.partition_point(|i| i.id < instance.id);
    model.instances.insert(at, instance);
    let at = model.worksheets.partition_point(|w| w.id < ws.id);
    model.worksheets.insert(at, ws.clone());
    (model, ws)
}

/// The openings of the parameters `openable` names that plan against no design, by parameter;
/// and why each of the others does not.
pub(super) fn trial(
    model: &SemanticModel,
    names: &NameMap,
    options: &PlanOptions,
    experiments: &Experiments,
) -> BTreeMap<NodeId, String> {
    openable(model, options)
        .into_iter()
        .filter_map(|info| {
            plan(model, names, options, experiments, info, &Designs::new())
                .err()
                .map(|why| (info.field.clone(), why))
        })
        .collect()
}

/// The first parameter of `failed` that `plan` reads, with why it has no opening.
pub(super) fn failed_read<'f>(
    plan: &WorksheetPlan,
    failed: &'f BTreeMap<NodeId, String>,
) -> Option<(&'f NodeId, &'f String)> {
    plan.parameters
        .iter()
        .find_map(|p| failed.get_key_value(&p.parameter))
}

/// `plan` blocked because it reads `parameter`, whose opening query is not planned for `why`.
pub(super) fn block(
    model: &SemanticModel,
    plan: WorksheetPlan,
    parameter: &NodeId,
    why: &str,
) -> WorksheetPlan {
    let source = model
        .parameter(parameter)
        .and_then(|p| p.value_field.as_ref())
        .map(FieldRef::to_xml)
        .unwrap_or_default();
    WorksheetPlan {
        worksheet: plan.worksheet,
        name: plan.name,
        datasource: plan.datasource,
        query: None,
        nothing: None,
        blockers: vec![b::PARAMETER.member("fieldDefault").at(
            Some(parameter),
            format!("{} ({why})", field_default_message(&source)),
        )],
        parameters: Vec::new(),
        module: None,
        controls: Vec::new(),
        guards: Vec::new(),
        totals: Vec::new(),
        warnings: Vec::new(),
        order_values_left_out: Vec::new(),
        finishing: None,
    }
}
