//! Counts over a [`Resolution`], for `rayfin-migrate resolve --summary` and the corpus test.

use std::collections::{BTreeMap, BTreeSet};

use rfm_ir::NodeId;
use rfm_ir::semantic::{CalcLevel, Place, ViewRole};
use rfm_ir::workbook::Role;
use serde::Serialize;

use crate::Resolution;

/// Counts over one workbook's resolution. Keys of the maps are the camel-case names used in the
/// JSON output of the semantic IR (diagnostic codes for [`Summary::diagnostics`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Summary {
    /// Fields by kind, parameters included.
    pub fields: BTreeMap<String, usize>,
    /// Calculated fields.
    pub calcs: CalcCounts,
    /// Worksheets and their visibility.
    pub worksheets: WorksheetCounts,
    /// Filters.
    pub filters: FilterCounts,
    /// Column instances.
    pub instances: InstanceCounts,
    /// Actions by type.
    pub actions: BTreeMap<String, usize>,
    /// Diagnostics by code.
    pub diagnostics: BTreeMap<String, usize>,
}

/// Counts of calculated fields.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CalcCounts {
    /// All calculated fields.
    pub total: usize,
    /// Calculated fields reached from a visible worksheet.
    pub reachable: usize,
    /// Calculated fields declared only by a sheet (ad-hoc calculations typed on a shelf).
    pub local: usize,
    /// Of those, the ones reached from a visible worksheet.
    pub reachable_local: usize,
    /// All calculated fields by status.
    pub status: BTreeMap<String, usize>,
    /// All calculated fields by level (resolved ones only).
    pub level: BTreeMap<String, usize>,
    /// Reachable calculated fields by status.
    pub reachable_status: BTreeMap<String, usize>,
    /// Reachable calculated fields by level.
    pub reachable_level: BTreeMap<String, usize>,
    /// Reachable calculated fields by stage.
    pub reachable_stage: BTreeMap<String, usize>,
    /// Calculated fields that depend on a parameter, transitively.
    pub parameter_dependent: usize,
    /// Reachable calculated fields that depend on a parameter, transitively.
    pub reachable_parameter_dependent: usize,
    /// Reachable calculated fields that depend on the clock, transitively.
    pub reachable_clock: usize,
    /// Reachable calculated fields that depend on the viewer, transitively.
    pub reachable_user: usize,
    /// Calculated fields with a level-of-detail expression in their closure.
    pub lod: usize,
    /// Reachable calculated fields with a level-of-detail expression in their closure.
    pub reachable_lod: usize,
    /// Reachable calculated fields whose own formula holds a level-of-detail expression.
    pub reachable_own_lod: usize,
    /// Reachable calculated fields by level-of-detail kind in their closure.
    pub reachable_lod_kinds: BTreeMap<String, usize>,
    /// Reachable row-level calculated fields that depend on a parameter.
    pub reachable_row_level_parameter_dependent: usize,
    /// Of those, the ones whose declared role is dimension.
    pub reachable_row_level_parameter_dependent_declared_dimension: usize,
    /// Of those, the ones placed as a dimension (on a shelf or encoding) by a visible worksheet.
    pub reachable_row_level_parameter_dependent_view_dimension: usize,
    /// Distinct functions called by reachable calculated fields.
    pub reachable_functions: usize,
}

/// Counts of worksheets.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorksheetCounts {
    /// All worksheets.
    pub total: usize,
    /// Visible worksheets.
    pub visible: usize,
    /// Placed on a dashboard.
    pub on_dashboard: usize,
    /// Shown by a story point, directly or through a dashboard.
    pub in_story: usize,
    /// Shown in a visible worksheet's tooltip.
    pub in_tooltip: usize,
    /// Visible worksheets whose grain is complete.
    pub visible_with_complete_grain: usize,
}

/// Counts of filters.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FilterCounts {
    /// All filters.
    pub total: usize,
    /// By stage (`undecided` when none).
    pub stage: BTreeMap<String, usize>,
    /// By kind.
    pub kind: BTreeMap<String, usize>,
    /// Marked as context filters.
    pub context: usize,
    /// Set by an action.
    pub from_action: usize,
    /// Depending on a parameter.
    pub parameter_driven: usize,
    /// Shown as a control.
    pub control: usize,
}

/// Counts of column instances.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstanceCounts {
    /// All instances.
    pub total: usize,
    /// Declared by a `column-instance` element.
    pub declared: usize,
    /// By derivation family.
    pub family: BTreeMap<String, usize>,
    /// By role in the view.
    pub role: BTreeMap<String, usize>,
    /// Instances with a quick table calculation.
    pub quick_table_calcs: usize,
    /// Instances with a quick table calculation placed on rows, columns or the marks card.
    pub quick_table_calcs_on_shelves: usize,
    /// Instances whose base field does not resolve.
    pub unresolved: usize,
}

/// The camel-case name of a unit variant, as its serde form.
fn name(value: &impl std::fmt::Debug) -> String {
    let debug = format!("{value:?}");
    let mut chars = debug.chars();
    match chars.next() {
        Some(first) => first.to_lowercase().chain(chars).collect(),
        None => String::new(),
    }
}

fn bump(map: &mut BTreeMap<String, usize>, key: String) {
    *map.entry(key).or_default() += 1;
}

/// Counts over a resolution.
#[must_use]
pub fn summarize(resolution: &Resolution) -> Summary {
    let model = &resolution.model;
    let mut summary = Summary::default();
    for field in &model.fields {
        bump(&mut summary.fields, name(&field.kind));
    }

    // Instances placed as dimensions by visible worksheets, by base field.
    let visible: BTreeSet<&NodeId> = model
        .worksheets
        .iter()
        .filter(|sheet| sheet.visibility.visible)
        .map(|sheet| &sheet.id)
        .collect();
    let mut view_dimensions: BTreeSet<&NodeId> = BTreeSet::new();
    let mut on_shelves: BTreeSet<&NodeId> = BTreeSet::new();
    for sheet in &model.worksheets {
        for usage in &sheet.usages {
            if !matches!(
                usage.place,
                Place::Rows | Place::Columns | Place::Encoding { .. }
            ) {
                continue;
            }
            let Some(instance) = usage
                .field
                .instance
                .as_ref()
                .and_then(|id| model.instance(id))
            else {
                continue;
            };
            on_shelves.insert(&instance.id);
            if visible.contains(&sheet.id)
                && instance.role == ViewRole::Dimension
                && let Some(field) = &instance.field
            {
                view_dimensions.insert(field);
            }
        }
    }

    let calcs = &mut summary.calcs;
    let mut functions = BTreeSet::new();
    for (field, calc) in model.calcs() {
        calcs.total += 1;
        calcs.local += usize::from(field.local);
        bump(&mut calcs.status, name(&calc.status));
        if let Some(level) = calc.level {
            bump(&mut calcs.level, name(&level));
        }
        let parameters = !calc.volatility.parameters.is_empty();
        calcs.parameter_dependent += usize::from(parameters);
        calcs.lod += usize::from(calc.lod.in_closure);
        if !field.reachable {
            continue;
        }
        calcs.reachable += 1;
        calcs.reachable_local += usize::from(field.local);
        bump(&mut calcs.reachable_status, name(&calc.status));
        if let Some(level) = calc.level {
            bump(&mut calcs.reachable_level, name(&level));
        }
        if let Some(stage) = calc.stage {
            bump(&mut calcs.reachable_stage, name(&stage));
        }
        calcs.reachable_parameter_dependent += usize::from(parameters);
        calcs.reachable_clock += usize::from(calc.volatility.clock);
        calcs.reachable_user += usize::from(calc.volatility.user);
        calcs.reachable_lod += usize::from(calc.lod.in_closure);
        calcs.reachable_own_lod += usize::from(calc.lod.own);
        for kind in &calc.lod.kinds {
            bump(&mut calcs.reachable_lod_kinds, name(kind));
        }
        if calc.level == Some(CalcLevel::RowLevel) && parameters {
            calcs.reachable_row_level_parameter_dependent += 1;
            calcs.reachable_row_level_parameter_dependent_declared_dimension +=
                usize::from(field.role == Some(Role::Dimension));
            calcs.reachable_row_level_parameter_dependent_view_dimension +=
                usize::from(view_dimensions.contains(&field.id));
        }
        functions.extend(calc.functions.iter());
    }
    calcs.reachable_functions = functions.len();

    let worksheets = &mut summary.worksheets;
    for sheet in &model.worksheets {
        worksheets.total += 1;
        let visibility = &sheet.visibility;
        worksheets.visible += usize::from(visibility.visible);
        worksheets.on_dashboard += usize::from(!visibility.dashboards.is_empty());
        worksheets.in_story += usize::from(!visibility.stories.is_empty());
        worksheets.in_tooltip += usize::from(!visibility.tooltips.is_empty());
        worksheets.visible_with_complete_grain +=
            usize::from(visibility.visible && sheet.grain.complete);
    }

    let filters = &mut summary.filters;
    for filter in &model.filters {
        filters.total += 1;
        let stage = filter
            .stage
            .map_or_else(|| "undecided".to_owned(), |s| name(&s));
        bump(&mut filters.stage, stage);
        let kind = match &filter.kind {
            rfm_ir::semantic::FilterKind::Members { mode, .. } => format!("members.{}", name(mode)),
            rfm_ir::semantic::FilterKind::MemberRange { .. } => "memberRange".to_owned(),
            rfm_ir::semantic::FilterKind::Range { .. } => "range".to_owned(),
            rfm_ir::semantic::FilterKind::RelativeDate { .. } => "relativeDate".to_owned(),
            rfm_ir::semantic::FilterKind::TopN { .. } => "topN".to_owned(),
            rfm_ir::semantic::FilterKind::Condition { .. } => "condition".to_owned(),
            rfm_ir::semantic::FilterKind::Tuples { .. } => "tuples".to_owned(),
            rfm_ir::semantic::FilterKind::Other { .. } => "other".to_owned(),
        };
        bump(&mut filters.kind, kind);
        filters.context += usize::from(filter.context);
        filters.from_action += usize::from(!filter.drivers.actions.is_empty());
        filters.parameter_driven += usize::from(!filter.drivers.parameters.is_empty());
        filters.control += usize::from(filter.drivers.control);
    }

    let instances = &mut summary.instances;
    for instance in &model.instances {
        instances.total += 1;
        instances.declared += usize::from(instance.declared);
        bump(
            &mut instances.family,
            instance.derivation.family().to_owned(),
        );
        bump(&mut instances.role, name(&instance.role));
        let quick = instance.has_quick_table_calc();
        instances.quick_table_calcs += usize::from(quick);
        instances.quick_table_calcs_on_shelves +=
            usize::from(quick && on_shelves.contains(&instance.id));
        instances.unresolved += usize::from(instance.field.is_none());
    }

    for action in &model.actions {
        bump(&mut summary.actions, name(&action.action_type));
    }
    for diagnostic in resolution.diagnostics.iter() {
        bump(
            &mut summary.diagnostics,
            diagnostic.code.as_str().to_owned(),
        );
    }
    summary
}
