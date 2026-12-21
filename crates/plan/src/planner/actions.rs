//! Action inputs: the filter that on-select filter actions set on a target, as a filter input
//! (`docs/spikes/filters.md`, "Action inputs").
//!
//! A filter action filters each target to the selected marks' tuples of its fields: the
//! targets of its mappings, or, for an action on all fields, the source worksheet's dimensions,
//! less generated geometry and worksheet-local calculations, each as the dimension derives it:
//! as it is, or the year, quarter, month, week, weekday or day of a date, as a part or a
//! truncation ([`action_fields`]). The target then filters on that derivation of its field.
//! A target's saved filter on Tableau's generated action field is the action's input when the
//! field is built from those fields, or from the target's copies of them by name in another
//! data source ([`generated_fields`]); one built from other fields is stale, and a selection
//! then is unserved by name (`staleActionField`). The filter it sets on a target is an input of
//! shape `members` (one field) or `tuples` (several, in the fields' order), whose id is
//! `action:<filter id>`; whoever sets its state applies the action's clearing rule, and the
//! module sees the resulting predicate alone. A target that saved no filter for the action gets
//! one here ([`with_action_filters`], kind [`ACTION_FILTER`]) that keeps every row, so that
//! every target is planned with the input in the saved state.
//!
//! An action on all fields whose sources show different fields has one shape per set of them
//! ([`action_shapes`], rule A6): a selection on a source sets the target's saved filter of its
//! shape and returns the others to their clearing state ([`shape_filters`], [`shape_links`]).
//!
//! Refused, and so planned at their state as before: such an action that does not show all
//! values on clearing, or whose target saved no filter (or several) for a shape, an action on
//! all fields whose source has another derivation of a field as a dimension (a time part, the
//! month and year, an aggregation, set membership), or two
//! derivations of one field, or a date part its data source's date settings decide otherwise, a
//! filter several actions (or a parameter, or the clock) set, a filter the actions do not set
//! on those fields, and an action that excludes all values on clearing a selection
//! on a target that saved no filter (the saved state's filter is then not known), and an
//! action mapped to a field with no scalar type (map geometry: no input holds its value).
//!
//! An action input that keeps every row in a state is not in Tableau's query there, so a
//! target whose filter for it cannot be planned plans without it in that state
//! (`worksheet::plan_worksheet`); a state in which it keeps fewer rows is then unserved by the
//! construct that blocks it, and the module is partial.
//!
//! An action on a field whose values a parameter decides is an input whose column is that of
//! the parameters' saved values; a module that cannot serve every state of them then serves a
//! selection at their saved values alone (`variants::at_saved_selections`).

use rfm_ir::NodeId;
use rfm_ir::plan::{
    ActionPlan, ActionWrite, FilterPredicate, FilterShape, FilterSource, HighlightPlan,
    HighlightRefusal, HighlightTarget, InputTest, Literal, ModuleInput, ModuleStatus,
    ParameterEffectKind, PlanInput, QueryModule, QueryVariant, ResultColumn, ScalarType,
    SelectionSource, SourceColumn, SourceGrain, UnservedAction, UnservedActionReason, VariantCase,
    WorksheetPlan,
};
use rfm_ir::semantic::{
    ACTION_FILTER, ActionClearing, ActionInfo, ActionType, DatePart, Field, FieldKind,
    FilterDrivers, FilterInfo, FilterKind, FilterScope, InstanceDerivation, MemberMode, PaneGrain,
    ResolvedField, SCENARIO_FILTER, SemanticModel, Stage, WorksheetSemantics,
};
use rfm_ir::workbook::{Activation, FieldRef};

use super::Deviation;
use super::filters::{Refusal, member_literal};
use crate::blockers as b;
use crate::dax;

/// A field an on-select filter action filters on, with the derivation of it that a selected
/// mark's tuple holds: the field as it is, or, for an action on all fields, the date part or
/// truncation its source shows as a dimension (rule A5, [`action_fields`]). It reads as the
/// field.
#[derive(Debug, Clone)]
pub(crate) struct ActionField<'m> {
    /// The field.
    pub(crate) field: &'m Field,
    /// What the action's tuples hold of it.
    pub(crate) derivation: InstanceDerivation,
}

impl<'m> ActionField<'m> {
    /// The field as it is.
    pub(crate) const fn as_is(field: &'m Field) -> Self {
        Self {
            field,
            derivation: InstanceDerivation::None,
        }
    }

    /// Whether it is `field` under `derivation`.
    fn is(&self, field: &NodeId, derivation: &InstanceDerivation) -> bool {
        self.field.id == *field && self.derivation == *derivation
    }

    /// The type of the values a tuple holds of it: an integer for a date part, the field's
    /// declared type otherwise. `None` when the field declares no scalar type.
    pub(crate) fn value_type(&self) -> Option<ScalarType> {
        let declared = self
            .field
            .datatype
            .as_ref()
            .and_then(crate::expr::scalar_type)?;
        Some(match self.derivation {
            InstanceDerivation::DatePart { .. } => ScalarType::Integer,
            _ => declared,
        })
    }
}

impl std::ops::Deref for ActionField<'_> {
    type Target = Field;

    fn deref(&self) -> &Field {
        self.field
    }
}

/// Whether an action on all fields filters on a source dimension of `derivation` of `field`
/// (rule A5): the field as it is; the year, quarter, month, week, weekday or day part, or the
/// truncation to the year, quarter, month, week or day, of a date or date-time field whose
/// data source's date settings do not decide the part in a way the planner does not
/// reproduce ([`crate::expr::DateSettings::blocks`]). The time parts and truncations, the
/// month/year and whole-date parts, aggregations and set membership are refused.
fn derivable(model: &SemanticModel, field: &Field, derivation: &InstanceDerivation) -> bool {
    use DatePart as P;
    let part = match derivation {
        InstanceDerivation::None => return true,
        InstanceDerivation::DatePart { part }
            if matches!(
                part,
                P::Year | P::Quarter | P::Month | P::Week | P::Weekday | P::Day
            ) =>
        {
            *part
        }
        InstanceDerivation::DateTrunc { part }
            if matches!(part, P::Year | P::Quarter | P::Month | P::Week | P::Day) =>
        {
            *part
        }
        _ => return false,
    };
    let temporal = field
        .datatype
        .as_ref()
        .and_then(crate::expr::scalar_type)
        .is_some_and(ScalarType::is_temporal);
    let info = model
        .datasources
        .iter()
        .find(|d| d.name == field.datasource);
    let settings = info
        .map_or(
            crate::expr::DateSettings::DEFAULT,
            crate::expr::DateSettings::of,
        )
        .for_field(info, &field.name);
    temporal && settings.blocks(part).is_none()
}

/// The fields an on-select filter action filters its targets on, in the order of a tuple: the
/// targets of its mappings in document order, each as it is; or, for an action on all fields,
/// the dimensions of its source worksheet in the order of their instances, less Measure Names,
/// generated geometry and calculations local to a worksheet (rule A, [`not_filtered_on`]), each
/// as the dimension derives it: as it is, or a date part or truncation (rule A5, [`derivable`]).
///
/// # Errors
///
/// An action that is not an on-select filter action, a mapping whose target does not resolve,
/// a source with a dimension of a derivation rule A5 does not take, a field that is a dimension
/// of a source under two derivations, sources whose dimensions differ, an action on no field,
/// and an action on a field with no scalar type (generated geometry, a spatial column, or one
/// with no declared type).
pub(crate) fn action_fields<'m>(
    model: &'m SemanticModel,
    action: &ActionInfo,
) -> Result<Vec<ActionField<'m>>, FieldsRefusal> {
    let mut shapes = action_shapes(model, action)?;
    match (shapes.pop(), shapes.is_empty()) {
        (Some(shape), true) => Ok(shape.fields),
        _ => Err(FieldsRefusal::SourcesDiffer),
    }
}

/// The sources of an on-select filter action that show one set of the fields it filters on,
/// and those fields, in the order of the first of them ([`action_fields`]).
#[derive(Debug, Clone)]
pub(crate) struct ActionShape<'m> {
    /// The sources, in the action's order.
    pub(crate) sources: Vec<NodeId>,
    /// The fields.
    pub(crate) fields: Vec<ActionField<'m>>,
}

/// The shapes of an on-select filter action ([`ActionShape`]): one for an action of mappings,
/// and one per set of fields its sources show for an action on all fields, in the order of
/// their first source (rule A6: a selection on a source filters each target on that source's
/// fields alone). Sources that show the same fields in another order are one shape. One shape
/// is what [`action_fields`] gives; a shape of several with no field is kept, and refused per
/// target ([`shape_filters`]).
///
/// # Errors
///
/// As [`action_fields`], but for sources whose dimensions differ.
pub(crate) fn action_shapes<'m>(
    model: &'m SemanticModel,
    action: &ActionInfo,
) -> Result<Vec<ActionShape<'m>>, FieldsRefusal> {
    if action.action_type != ActionType::Filter || action.activation != Some(Activation::Select) {
        return Err(FieldsRefusal::NotSelect);
    }
    let mut shapes: Vec<ActionShape> = Vec::new();
    if action.all_fields {
        let mut per_source: Vec<(Vec<NodeId>, Vec<Level>)> = Vec::new();
        for source in &action.sources {
            let ws = model.worksheet(source).ok_or_else(|| {
                FieldsRefusal::Unresolved(format!("the source {source} is not a worksheet"))
            })?;
            let mut ids: Vec<Level> = Vec::new();
            for id in &ws.grain.dimensions {
                let instance = model.instance(id).ok_or_else(|| {
                    FieldsRefusal::Unresolved(format!("the dimension {id} is not an instance"))
                })?;
                let Some(field) = instance.field.as_ref().and_then(|f| model.field(f)) else {
                    return Err(FieldsRefusal::Unresolved(format!(
                        "the dimension {id} has no field"
                    )));
                };
                if field.kind == FieldKind::MeasureNames {
                    continue;
                }
                let derived = instance.derivation != InstanceDerivation::None;
                if (derived && not_filtered_on(field))
                    || !derivable(model, field, &instance.derivation)
                {
                    return Err(FieldsRefusal::Derived {
                        dimension: id.clone(),
                        derivation: instance.derivation.clone(),
                    });
                }
                if not_filtered_on(field) {
                    continue;
                }
                let key = (field.id.clone(), instance.derivation.clone());
                if ids.contains(&key) {
                    continue;
                }
                if ids.iter().any(|(f, _)| *f == field.id) {
                    return Err(FieldsRefusal::Derivations {
                        dimension: id.clone(),
                        derivation: instance.derivation.clone(),
                    });
                }
                ids.push(key);
            }
            let same = |prev: &[(NodeId, InstanceDerivation)]| {
                prev.len() == ids.len() && prev.iter().all(|k| ids.contains(k))
            };
            match per_source.iter_mut().find(|(_, prev)| same(prev)) {
                Some((sources, _)) => sources.push(source.clone()),
                None => per_source.push((vec![source.clone()], ids)),
            }
        }
        for (sources, ids) in per_source {
            let mut fields = Vec::with_capacity(ids.len());
            for (id, derivation) in ids {
                let field = model.field(&id).ok_or_else(|| {
                    FieldsRefusal::Unresolved(format!("the field {id} is not in the model"))
                })?;
                fields.push(ActionField { field, derivation });
            }
            shapes.push(ActionShape { sources, fields });
        }
    } else {
        let mut fields: Vec<ActionField> = Vec::new();
        for mapping in &action.mappings {
            let field = mapping
                .target
                .field
                .as_ref()
                .and_then(|f| model.field(f))
                .ok_or_else(|| {
                    FieldsRefusal::Unresolved(
                        "a mapping's target field does not resolve".to_owned(),
                    )
                })?;
            if !fields.iter().any(|f| f.id == field.id) {
                fields.push(ActionField::as_is(field));
            }
        }
        shapes.push(ActionShape {
            sources: action.sources.clone(),
            fields,
        });
    }
    if shapes.len() < 2 && shapes.iter().all(|s| s.fields.is_empty()) {
        return Err(FieldsRefusal::NoField);
    }
    if let Some(field) = shapes
        .iter()
        .flat_map(|s| &s.fields)
        .find(|f| f.value_type().is_none())
    {
        return Err(FieldsRefusal::NoScalarType(field.id.clone()));
    }
    Ok(shapes)
}

/// Why [`action_fields`] has no fields for an action.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum FieldsRefusal {
    /// The action is not an on-select filter action.
    NotSelect,
    /// A source, a dimension, a field or a mapping's target does not resolve.
    Unresolved(String),
    /// A dimension of a source of an action on all fields is a derivation of its field that
    /// rule A5 does not take ([`derivable`]).
    Derived {
        /// The dimension.
        dimension: NodeId,
        /// Its derivation.
        derivation: InstanceDerivation,
    },
    /// A dimension of a source of an action on all fields derives a field that another
    /// dimension of the source derives otherwise (the year and the quarter of one date): which
    /// of the two a target's generated field holds is not established.
    Derivations {
        /// The second dimension.
        dimension: NodeId,
        /// Its derivation.
        derivation: InstanceDerivation,
    },
    /// The sources' dimensions differ.
    SourcesDiffer,
    /// The action filters on no field.
    NoField,
    /// The field has no scalar type.
    NoScalarType(NodeId),
}

impl FieldsRefusal {
    /// The reason a target of the action is not applied its selection (none for an action that
    /// is not an on-select filter action).
    const fn reason(&self) -> Option<UnservedActionReason> {
        Some(match self {
            Self::NotSelect => return None,
            Self::Unresolved(_) | Self::NoField => UnservedActionReason::NoField,
            Self::Derived { derivation, .. } | Self::Derivations { derivation, .. } => {
                match derivation {
                    InstanceDerivation::DatePart { .. } => UnservedActionReason::DatePart,
                    InstanceDerivation::DateTrunc { .. } => UnservedActionReason::DateTrunc,
                    _ => UnservedActionReason::Derivation,
                }
            }
            Self::SourcesDiffer => UnservedActionReason::SourcesDiffer,
            Self::NoScalarType(_) => UnservedActionReason::NoScalarType,
        })
    }
}

impl std::fmt::Display for FieldsRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotSelect => f.write_str("not an on-select filter action"),
            Self::Unresolved(what) => f.write_str(what),
            Self::Derived {
                dimension,
                derivation,
            } => write!(
                f,
                "the dimension {dimension} is a derivation of its field ({}) that an action on \
                 all fields is not planned on: only a field as it is, or the year, quarter, \
                 month, week, weekday or day of a date whose date settings the planner \
                 reproduces",
                derivation.family()
            ),
            Self::Derivations {
                dimension,
                derivation,
            } => write!(
                f,
                "the dimension {dimension} derives a field ({}) that another dimension of the \
                 source derives otherwise: an action on all fields is planned on one \
                 derivation of each field",
                derivation.family()
            ),
            Self::SourcesDiffer => f.write_str("the sources' dimensions differ"),
            Self::NoField => f.write_str("the action filters on no field"),
            Self::NoScalarType(id) => write!(
                f,
                "the field {id} has no scalar type (a geometry, a set, or no declared type): no \
                 input holds its value"
            ),
        }
    }
}

/// Whether an action on all fields leaves a dimension of its source out of the fields it
/// filters on (rule A): generated geometry (latitude, longitude, geometry) and a calculation
/// local to a worksheet. Tableau's own generated action fields leave them out: of the 173
/// actions on all fields of the census whose targets saved one, 169 depend on exactly the
/// source's dimensions less these, none on the dimensions with them, and 4 on neither (stale,
/// [`stale`]) (`docs/spikes/filters.md`, tenth pass).
fn not_filtered_on(field: &Field) -> bool {
    matches!(
        field.kind,
        FieldKind::GeneratedLatitude | FieldKind::GeneratedLongitude | FieldKind::GeneratedGeometry
    ) || (field.local && field.kind == FieldKind::Calculated)
}

/// The fields a generated action field (`[Action (...)]`) on a target stands for, as the
/// target reads them, when it is built from `fields`, the fields the action filters on now.
///
/// With the levels of its definition ([`Field::levels`]): `fields` themselves when the levels
/// are exactly them, each under its derivation (`[qr:Date:ok]` is the quarter of `[Date]`);
/// else, when the levels are as many fields named as they are under the same derivations (the
/// target's own copies, in another data source), those copies in the order of `fields`.
/// Without levels (a level that does not resolve), the fields it depends on, the same way, for
/// fields as they are only. A copy whose date settings decide its derivation otherwise
/// ([`derivable`]) is not one. `None` when it is built from other fields.
pub(crate) fn generated_fields<'m>(
    model: &'m SemanticModel,
    generated: &Field,
    fields: &[ActionField<'m>],
) -> Option<Vec<ActionField<'m>>> {
    let levels: Vec<(NodeId, InstanceDerivation)> = if generated.levels.is_empty() {
        if fields
            .iter()
            .any(|f| f.derivation != InstanceDerivation::None)
        {
            return None;
        }
        generated
            .depends_on
            .iter()
            .map(|id| (id.clone(), InstanceDerivation::None))
            .collect()
    } else {
        generated
            .levels
            .iter()
            .map(|l| (l.field.clone(), l.derivation.clone()))
            .collect()
    };
    let distinct = levels
        .iter()
        .enumerate()
        .all(|(i, level)| !levels.iter().take(i).any(|l| l == level));
    if !distinct || levels.len() != fields.len() {
        return None;
    }
    if fields
        .iter()
        .all(|f| levels.iter().any(|(id, d)| f.is(id, d)))
    {
        return Some(fields.to_vec());
    }
    let mut out: Vec<ActionField> = Vec::new();
    for field in fields {
        let mut named = levels.iter().filter_map(|(id, derivation)| {
            let copy = model.field(id)?;
            (copy.name == field.name && *derivation == field.derivation).then_some(copy)
        });
        let one = named.next()?;
        if named.next().is_some()
            || out.iter().any(|f| f.id == one.id)
            || !derivable(model, one, &field.derivation)
        {
            return None;
        }
        out.push(ActionField {
            field: one,
            derivation: field.derivation.clone(),
        });
    }
    Some(out)
}

/// Why `filter`, a target's filter that an action names, is not an action input whatever its
/// field: several actions set it, a parameter or a control also sets it, it reads the clock, or
/// it is at a stage an action input does not take. `None` when none of these holds.
fn input_refusal(model: &SemanticModel, filter: &FilterInfo) -> Option<&'static str> {
    if filter.drivers.actions.len() > 1 {
        Some("several actions set it")
    } else if !filter.drivers.parameters.is_empty() {
        Some("a parameter also sets it")
    } else if filter.drivers.control {
        Some("a filter control also sets it")
    } else if super::param_filters::reads_clock(model, filter) {
        Some("it reads the clock")
    } else if !matches!(
        filter.stage,
        Some(Stage::DimensionFilter | Stage::ContextFilter)
    ) {
        Some("it is at a stage an action input does not take")
    } else {
        None
    }
}

/// The action input that sets `filter`: the one on-select filter action that sets it and the
/// fields it filters on. `None` for every other filter (see the module's documentation). For an
/// action of several shapes ([`action_shapes`]), `filter` is the target's filter of one shape
/// ([`shape_filters`]) and the fields are that shape's.
pub(crate) fn action_input<'m>(
    model: &'m SemanticModel,
    filter: &FilterInfo,
) -> Option<(&'m ActionInfo, Vec<ActionField<'m>>)> {
    let FilterScope::Worksheet { worksheet } = &filter.scope else {
        return None;
    };
    if filter.id.kind() == SCENARIO_FILTER.as_str() || input_refusal(model, filter).is_some() {
        return None;
    }
    let [id] = filter.drivers.actions.as_slice() else {
        return None;
    };
    let action = model.actions.iter().find(|a| a.id == *id)?;
    let shapes = action_shapes(model, action).ok()?;
    if filter.id.kind() != ACTION_FILTER.as_str() {
        let generated = filter.field.field.as_ref().and_then(|f| model.field(f))?;
        if generated.kind != FieldKind::ActionFilter {
            return None;
        }
        if let [shape] = shapes.as_slice() {
            return Some((action, generated_fields(model, generated, &shape.fields)?));
        }
        let (_, fields) = shape_filters(model, action, worksheet, &shapes)
            .ok()?
            .into_iter()
            .find(|(f, _)| f.id == filter.id)?;
        return Some((action, fields));
    }
    let [shape] = shapes.as_slice() else {
        return None;
    };
    Some((action, shape.fields.clone()))
}

/// The sources whose selection sets the action input of `filter` ([`action_input`]): those of
/// its shape when its action has several ([`action_shapes`]); empty when every source's does.
pub(crate) fn action_input_sources(model: &SemanticModel, filter: &FilterInfo) -> Vec<NodeId> {
    let FilterScope::Worksheet { worksheet } = &filter.scope else {
        return Vec::new();
    };
    let [id] = filter.drivers.actions.as_slice() else {
        return Vec::new();
    };
    let Some(action) = model.actions.iter().find(|a| a.id == *id) else {
        return Vec::new();
    };
    let Ok(shapes) = action_shapes(model, action) else {
        return Vec::new();
    };
    if shapes.len() < 2 {
        return Vec::new();
    }
    let Ok(held) = shape_filters(model, action, worksheet, &shapes) else {
        return Vec::new();
    };
    held.iter()
        .zip(&shapes)
        .find(|((f, _), _)| f.id == filter.id)
        .map(|(_, shape)| shape.sources.clone())
        .unwrap_or_default()
}

/// A target's filter that one shape of an action sets, with the fields it filters on.
type ShapeFilter<'m> = (&'m FilterInfo, Vec<ActionField<'m>>);

/// A field and the derivation of it a source shows.
type Level = (NodeId, InstanceDerivation);

/// The filter of `target` that each of `shapes` (an action's, several: [`action_shapes`]) sets,
/// with the fields it filters on, in the order of `shapes` (rule A6). A selection on a source
/// sets its shape's filter and returns every other shape's to all values, as clearing does:
/// Tableau replaces the selection and does not intersect it (`docs/spikes/filters.md`,
/// twenty-first pass).
///
/// # Errors
///
/// The reason the target is not applied the action, and why in words: an action that does not
/// show all values on clearing, a target that is not a worksheet, a field outside the target's
/// data sources, a shape with no field, a shape the target saved no filter of or several, one
/// filter of two shapes, and a shape's filter that cannot be an input ([`input_refusal`]).
pub(crate) fn shape_filters<'m>(
    model: &'m SemanticModel,
    action: &ActionInfo,
    target: &NodeId,
    shapes: &[ActionShape<'m>],
) -> Result<Vec<ShapeFilter<'m>>, (UnservedActionReason, String)> {
    let differ = |why: String| Err((UnservedActionReason::SourcesDiffer, why));
    let named = |sources: &[NodeId]| {
        sources
            .iter()
            .map(NodeId::as_str)
            .collect::<Vec<_>>()
            .join(", ")
    };
    if action.clearing != Some(ActionClearing::ShowAll) {
        return differ(
            "the action's sources show different fields and it does not show all values on \
             clearing: what a selection on one source leaves of the filter another source set \
             is not shown"
                .to_owned(),
        );
    }
    let Some(ws) = model.worksheet(target) else {
        return Err((
            UnservedActionReason::Unread,
            format!("the target {target} is not a worksheet"),
        ));
    };
    if let Some(field) = shapes
        .iter()
        .flat_map(|s| &s.fields)
        .find(|f| !ws.datasources.contains(&f.datasource))
    {
        return Err((
            UnservedActionReason::DifferentSource,
            format!(
                "the field {} the action filters on is not in the target's data sources",
                field.id
            ),
        ));
    }
    let held: Vec<(&FilterInfo, &Field)> = ws
        .filters
        .iter()
        .filter_map(|id| model.filter(id))
        .filter(|f| f.drivers.actions.contains(&action.id))
        .filter_map(|f| {
            let generated = f.field.field.as_ref().and_then(|g| model.field(g))?;
            (generated.kind == FieldKind::ActionFilter).then_some((f, generated))
        })
        .collect();
    let mut out: Vec<(&FilterInfo, Vec<ActionField>)> = Vec::new();
    for shape in shapes {
        if shape.fields.is_empty() {
            return differ(format!(
                "the source(s) {} show no field the action filters on: what a selection there \
                 does to the targets is not shown",
                named(&shape.sources)
            ));
        }
        let mut built = held.iter().filter_map(|(f, generated)| {
            generated_fields(model, generated, &shape.fields).map(|fields| (*f, fields))
        });
        let Some((filter, fields)) = built.next() else {
            return differ(format!(
                "the target saved no filter on the fields of the source(s) {}: the filter a \
                 selection there sets is not in the workbook",
                named(&shape.sources)
            ));
        };
        if built.next().is_some() {
            return differ(format!(
                "the target holds several filters on the fields of the source(s) {}",
                named(&shape.sources)
            ));
        }
        if out.iter().any(|(f, _)| f.id == filter.id) {
            return differ(format!(
                "the target's filter {} is on the fields of two of the action's sources",
                filter.id
            ));
        }
        if let Some(why) = input_refusal(model, filter) {
            return Err((
                UnservedActionReason::TargetFilter,
                format!("the target's filter {} for the action: {why}", filter.id),
            ));
        }
        out.push((filter, fields));
    }
    Ok(out)
}

/// The id and shape of the action input that sets `filter` ([`action_input`]).
pub(crate) fn action_input_id(
    model: &SemanticModel,
    filter: &FilterInfo,
) -> Option<(String, FilterShape)> {
    let (_, fields) = action_input(model, filter)?;
    let shape = if fields.len() == 1 {
        FilterShape::Members
    } else {
        FilterShape::Tuples
    };
    Some((format!("action:{}", filter.id), shape))
}

/// `model` with a filter on each target of an on-select filter action that saved none
/// (kind [`ACTION_FILTER`], every member, set by the action alone), and with each target's
/// saved filter that names no action set by the action of several shapes that builds it
/// ([`shape_links`]): unchanged when every target has one and no such filter is left.
/// Idempotent.
#[must_use]
pub fn with_action_filters(model: &SemanticModel) -> std::borrow::Cow<'_, SemanticModel> {
    let added = action_filters(model);
    let links = shape_links(model);
    if added.is_empty() && links.is_empty() {
        return std::borrow::Cow::Borrowed(model);
    }
    let mut out = model.clone();
    for (filter, action) in links {
        if let Some(f) = out.filters.iter_mut().find(|f| f.id == filter) {
            f.drivers.actions.push(action);
        }
    }
    for (ws_id, filter, reaches) in added {
        let id = filter.id.clone();
        out.filters.push(filter);
        if let Some(ws) = out.worksheets.iter_mut().find(|w| w.id == ws_id) {
            ws.filters.push(id);
            ws.filters.sort();
            for field in reaches {
                if !ws.reaches.contains(&field) {
                    ws.reaches.push(field);
                }
            }
            ws.reaches.sort();
        }
    }
    out.filters.sort_by(|a, b| a.id.cmp(&b.id));
    std::borrow::Cow::Owned(out)
}

/// The saved filters of targets that an on-select filter action of several shapes
/// ([`action_shapes`]) sets though they name no action, each with that action (rule A6).
/// Tableau saves a target's filter on each generated action field without the action's name
/// (`user:ui-action-filter`) when the action's sources show different fields, one filter per
/// set of fields. Such a filter is the action's when its generated field is built from the
/// fields of one of the action's shapes ([`generated_fields`]), and no other on-select filter
/// action that targets the worksheet builds it from its fields; one that several could set
/// stays unlinked, and the action's shape then has no filter on the target (`sourcesDiffer`).
/// An action of one shape links none: it filters through its own filter
/// ([`action_filters`]), and the saved one keeps its saved state.
fn shape_links(model: &SemanticModel) -> Vec<(NodeId, NodeId)> {
    let mut claims: Vec<(NodeId, NodeId, bool)> = Vec::new();
    for action in &model.actions {
        let Ok(shapes) = action_shapes(model, action) else {
            continue;
        };
        for target in &action.targets {
            let Some(ws) = model.worksheet(target) else {
                continue;
            };
            for filter in ws.filters.iter().filter_map(|id| model.filter(id)) {
                if !filter.drivers.actions.is_empty()
                    || !filter.drivers.parameters.is_empty()
                    || filter.drivers.control
                    || !matches!(&filter.scope, FilterScope::Worksheet { worksheet } if worksheet == target)
                {
                    continue;
                }
                let Some(generated) = filter.field.field.as_ref().and_then(|f| model.field(f))
                else {
                    continue;
                };
                if generated.kind != FieldKind::ActionFilter
                    || !shapes
                        .iter()
                        .any(|s| generated_fields(model, generated, &s.fields).is_some())
                {
                    continue;
                }
                if !claims
                    .iter()
                    .any(|(f, a, _)| *f == filter.id && *a == action.id)
                {
                    claims.push((filter.id.clone(), action.id.clone(), shapes.len() > 1));
                }
            }
        }
    }
    claims
        .iter()
        .filter(|(filter, _, several)| {
            *several && claims.iter().filter(|(f, ..)| f == filter).count() == 1
        })
        .map(|(filter, action, _)| (filter.clone(), action.clone()))
        .collect()
}
/// The filters [`with_action_filters`] adds: the target's id, the filter, and the fields the
/// target then reaches.
fn action_filters(model: &SemanticModel) -> Vec<(NodeId, FilterInfo, Vec<NodeId>)> {
    let mut out = Vec::new();
    for action in &model.actions {
        let Ok(fields) = action_fields(model, action) else {
            continue;
        };
        if !matches!(
            action.clearing,
            Some(ActionClearing::ShowAll | ActionClearing::KeepFiltered)
        ) {
            continue;
        }
        let Some(first) = fields.first() else {
            continue;
        };
        for target in &action.targets {
            if action.dashboard_target && action.sources.contains(target) {
                continue;
            }
            let Some(ws) = model.worksheet(target) else {
                continue;
            };
            if !ws.visibility.visible
                || fields
                    .iter()
                    .any(|f| !ws.datasources.contains(&f.datasource))
            {
                continue;
            }
            let id = target.child(ACTION_FILTER, action.id.path());
            let held = ws.filters.iter().any(|f| {
                *f == id
                    || model.filter(f).is_some_and(|f| {
                        f.drivers.actions.contains(&action.id) && !stale(model, f, &fields)
                    })
            });
            if held {
                continue;
            }
            out.push((
                target.clone(),
                FilterInfo {
                    id,
                    scope: FilterScope::Worksheet {
                        worksheet: target.clone(),
                    },
                    field: ResolvedField {
                        reference: FieldRef::new(Some(&first.datasource), &first.name),
                        instance: None,
                        field: Some(first.id.clone()),
                    },
                    kind: FilterKind::Members {
                        mode: MemberMode::All,
                        members: Vec::new(),
                        ranges: Vec::new(),
                    },
                    stage: Some(Stage::DimensionFilter),
                    context: false,
                    hidden: false,
                    drivers: FilterDrivers {
                        actions: vec![action.id.clone()],
                        ..FilterDrivers::default()
                    },
                    references: Vec::new(),
                    group: None,
                    saved: None,
                    group_form: None,
                    condition: None,
                },
                fields.iter().map(|f| f.id.clone()).collect(),
            ));
        }
    }
    out
}

/// The start of the id of the input that stands for the selection of an action whose filter the
/// plan does not apply to a target ([`unserved_actions`]): `action:unserved:<target path>/<action
/// path>`.
pub const UNSERVED_ACTION_INPUT: &str = "action:unserved:";

/// The id of the input that stands for the selection of `action` on `target`, which the plan
/// does not apply ([`UNSERVED_ACTION_INPUT`]).
#[must_use]
pub fn unserved_action_input(target: &NodeId, action: &NodeId) -> String {
    format!("{UNSERVED_ACTION_INPUT}{}/{}", target.path(), action.path())
}

/// Whether `id` is the input of a selection the plan does not apply
/// ([`unserved_action_input`]): its state is `all` while nothing is selected, and any other
/// state is a selection, which the target's module leaves unserved.
#[must_use]
pub fn is_unserved_action_input(id: &str) -> bool {
    id.starts_with(UNSERVED_ACTION_INPUT)
}

/// The on-select filter actions whose selection the plan does not apply to a planned target
/// (one in `worksheets` with a query, other than a source of an action on a dashboard): no
/// action input of `inputs` (the plan's) is set by the action on it. One entry per action and
/// reason, by action id then reason; the targets sorted.
pub(crate) fn unserved_actions(
    model: &SemanticModel,
    worksheets: &[WorksheetPlan],
    inputs: &[PlanInput],
) -> Vec<UnservedAction> {
    let mut out: Vec<UnservedAction> = Vec::new();
    for action in &model.actions {
        if action.action_type != ActionType::Filter || action.activation != Some(Activation::Select)
        {
            continue;
        }
        let shapes = action_shapes(model, action);
        let mut entries: Vec<UnservedAction> = Vec::new();
        for target in &action.targets {
            if action.dashboard_target && action.sources.contains(target) {
                continue;
            }
            let planned = worksheets
                .iter()
                .any(|w| w.worksheet == *target && w.query.is_some());
            let served = inputs.iter().any(|i| {
                matches!(
                    i,
                    PlanInput::Filter {
                        source: FilterSource::Action { actions, worksheet },
                        ..
                    } if worksheet == target && actions.contains(&action.id)
                )
            });
            if !planned || served {
                continue;
            }
            let Some((reason, detail)) = unserved_reason(model, action, target, &shapes) else {
                continue;
            };
            match entries.iter_mut().find(|e| e.reason == reason) {
                Some(entry) => entry.targets.push(target.clone()),
                None => entries.push(UnservedAction {
                    action: action.id.clone(),
                    caption: action
                        .caption
                        .clone()
                        .unwrap_or_else(|| action.name.clone()),
                    sources: action.sources.clone(),
                    targets: vec![target.clone()],
                    reason,
                    detail,
                }),
            }
        }
        for entry in &mut entries {
            entry.targets.sort();
            entry.sources.sort();
        }
        out.extend(entries);
    }
    out.sort_by(|a, b| (&a.action, a.reason).cmp(&(&b.action, b.reason)));
    out
}

/// The record of each on-select filter action that sets an input of `inputs` (the plan's) or
/// that `unserved` lists: its planned sources pane by pane ([`source_grains`]) and its writes,
/// the real inputs with the target's fields and the unserved targets' inputs with none. By
/// action id. The same with or without modules: the unserved targets' inputs are named from
/// `unserved`, not read from `inputs`.
pub(crate) fn action_plans(
    model: &SemanticModel,
    worksheets: &[WorksheetPlan],
    inputs: &[PlanInput],
    unserved: &[UnservedAction],
) -> Vec<ActionPlan> {
    let mut out = Vec::new();
    for action in &model.actions {
        if action.action_type != ActionType::Filter || action.activation != Some(Activation::Select)
        {
            continue;
        }
        let mut writes: Vec<ActionWrite> = Vec::new();
        for input in inputs {
            let PlanInput::Filter {
                id,
                source: FilterSource::Action { actions, worksheet },
                ..
            } = input
            else {
                continue;
            };
            if !actions.contains(&action.id) || is_unserved_action_input(id) {
                continue;
            }
            let filter = model
                .filters
                .iter()
                .find(|f| id.strip_prefix("action:") == Some(f.id.as_str()));
            let fields = filter
                .and_then(|f| action_input(model, f))
                .map(|(_, fields)| fields.iter().map(|f| f.id.clone()).collect())
                .unwrap_or_default();
            writes.push(ActionWrite {
                input: id.clone(),
                target: worksheet.clone(),
                fields,
                sources: filter
                    .map(|f| action_input_sources(model, f))
                    .unwrap_or_default(),
                clearing: action.clearing,
            });
        }
        for entry in unserved.iter().filter(|u| u.action == action.id) {
            for target in &entry.targets {
                writes.push(ActionWrite {
                    input: unserved_action_input(target, &action.id),
                    target: target.clone(),
                    fields: Vec::new(),
                    sources: Vec::new(),
                    clearing: action.clearing,
                });
            }
        }
        if writes.is_empty() {
            continue;
        }
        writes.sort_by(|a, b| a.input.cmp(&b.input));
        writes.dedup_by(|a, b| a.input == b.input);
        // An action of several shapes carries grains only when one of its targets is served,
        // so that an unserved action's record is as it was.
        let shapes = action_shapes(model, action)
            .ok()
            .filter(|s| s.len() < 2 || writes.iter().any(|w| !w.sources.is_empty()))
            .unwrap_or_default();
        let mut sources: Vec<SelectionSource> = action
            .sources
            .iter()
            .filter_map(|source| {
                let plan = worksheets.iter().find(|w| w.worksheet == *source)?;
                let query = plan.query.as_ref()?;
                let ws = model.worksheet(source)?;
                let fields = shapes
                    .iter()
                    .find(|s| s.sources.contains(source))
                    .and_then(|s| selected_fields(model, action, &s.fields));
                Some(SelectionSource {
                    worksheet: source.clone(),
                    grains: fields
                        .as_deref()
                        .map(|fields| source_grains(model, ws, &query.result, fields))
                        .unwrap_or_default(),
                })
            })
            .collect();
        sources.sort_by(|a, b| a.worksheet.cmp(&b.worksheet));
        out.push(ActionPlan {
            id: action.id.clone(),
            caption: action
                .caption
                .clone()
                .unwrap_or_else(|| action.name.clone()),
            sources,
            writes,
        });
    }
    out.sort_by(|a, b| a.id.cmp(&b.id));
    out
}

/// Highlight actions do not set query inputs. Record their projection over the planned results.
pub(crate) fn highlight_plans(
    model: &SemanticModel,
    worksheets: &[WorksheetPlan],
) -> Vec<HighlightPlan> {
    let mut out: Vec<_> = model
        .actions
        .iter()
        .filter(|action| action.action_type == ActionType::Highlight)
        .map(|action| highlight_plan(model, worksheets, action))
        .collect();
    out.sort_by(|a, b| a.id.cmp(&b.id));
    out
}

fn highlight_plan(
    model: &SemanticModel,
    worksheets: &[WorksheetPlan],
    action: &ActionInfo,
) -> HighlightPlan {
    let mut record = HighlightPlan {
        id: action.id.clone(),
        caption: action
            .caption
            .clone()
            .unwrap_or_else(|| action.name.clone()),
        fields: Vec::new(),
        sources: Vec::new(),
        targets: Vec::new(),
        refused: Vec::new(),
    };
    if let Some((construct, reason)) = highlight_action_refusal(action) {
        record.refused.push(HighlightRefusal {
            construct: construct.to_owned(),
            worksheet: None,
            reason,
        });
        return record;
    }
    if action.highlight_fields.is_empty() {
        record.refused.push(HighlightRefusal {
            construct: "highlightField".to_owned(),
            worksheet: None,
            reason: "the action names no field".to_owned(),
        });
        return record;
    }

    let mut fields = Vec::new();
    for named in &action.highlight_fields {
        let field = named.field.as_ref().and_then(|id| model.field(id));
        if let Some(field) = field
            && named.refusal.is_none()
        {
            fields.push(field);
        } else {
            record.refused.push(HighlightRefusal {
                construct: "highlightField".to_owned(),
                worksheet: None,
                reason: format!(
                    "{:?}: {}",
                    named.caption,
                    named
                        .refusal
                        .as_deref()
                        .unwrap_or("no field has that caption")
                ),
            });
        }
    }
    if !record.refused.is_empty() {
        return record;
    }
    record.fields = fields.iter().map(|field| field.id.clone()).collect();

    // The worksheet plans are in id order.
    for plan in worksheets {
        let source = action.sources.contains(&plan.worksheet);
        let target = action.targets.contains(&plan.worksheet);
        if !source && !target {
            continue;
        }
        let (Some(ws), Some(query)) = (model.worksheet(&plan.worksheet), &plan.query) else {
            continue;
        };
        let as_is: Vec<ActionField> = fields.iter().copied().map(ActionField::as_is).collect();
        let mut grains = source_grains(model, ws, &query.result, &as_is);
        if source {
            record.sources.push(SelectionSource {
                worksheet: ws.id.clone(),
                grains: if target {
                    grains.clone()
                } else {
                    std::mem::take(&mut grains)
                },
            });
        }
        if !target {
            continue;
        }
        if grains
            .first()
            .is_some_and(|first| grains.iter().skip(1).any(|g| g.absent != first.absent))
        {
            record.refused.push(HighlightRefusal {
                construct: "highlightTarget".to_owned(),
                worksheet: Some(ws.id.clone()),
                reason: "its panes carry different fields of the action".to_owned(),
            });
        } else {
            record.targets.push(HighlightTarget {
                worksheet: ws.id.clone(),
                grains,
            });
        }
    }
    record
}

fn highlight_action_refusal(action: &ActionInfo) -> Option<(&'static str, String)> {
    match &action.activation {
        Some(Activation::Select) if action.all_fields => Some((
            "highlightAllFields",
            "the action matches all fields".to_owned(),
        )),
        Some(Activation::Select) if action.highlight_date_time => Some((
            "highlightAllFields",
            "the action matches date-time fields".to_owned(),
        )),
        Some(Activation::Select) => None,
        Some(Activation::Hover) => Some((
            "activationHover",
            "Tableau runs it when the pointer rests on a mark, and the app wires only actions on \
             select"
                .to_owned(),
        )),
        // Tableau writes no activation type for an action run from the tooltip menu.
        Some(Activation::Menu) | None => Some((
            "activationMenu",
            "Tableau runs it from a mark's tooltip menu, and the app wires only actions on select"
                .to_owned(),
        )),
        Some(Activation::Unknown(activation)) => Some((
            "activationUnknown",
            format!("the workbook names an activation `{activation}` the tool does not know"),
        )),
    }
}

/// The fields a source's marks carry for `action`, by position with `fields`
/// ([`action_fields`]): `fields` for an action on all fields; for an action of mappings, each
/// mapping's source field as it is (its target's when it names none), in the order of `fields`.
/// `None` when a source field does not resolve.
fn selected_fields<'m>(
    model: &'m SemanticModel,
    action: &ActionInfo,
    fields: &[ActionField<'m>],
) -> Option<Vec<ActionField<'m>>> {
    if action.all_fields {
        return Some(fields.to_vec());
    }
    fields
        .iter()
        .map(|target| {
            let mapping = action
                .mappings
                .iter()
                .find(|m| m.target.field.as_ref() == Some(&target.id))?;
            match mapping.source.as_ref().and_then(|s| s.field.as_ref()) {
                Some(id) => model.field(id).map(ActionField::as_is),
                None => Some(target.clone()),
            }
        })
        .collect()
}

/// What each drawn pane of `ws`, a source of an action on `fields`, carries of them: each field
/// as the result column of the pane's dimension that is the field under the derivation the
/// action filters on (as it is, or a date part or truncation of it), or the fields no such
/// dimension is (`absent`). With several panes Tableau draws every one but the first (the
/// marks card for all panes), as the grain's planning does; a worksheet whose grain lists no
/// pane is one pane, numbered 0, of its dimensions. A dimension the result does not carry
/// counts as absent: the app has no value of it to read. A pane with no dimension at all is
/// marked so (`no_dimension`): Tableau filters nothing when its one mark is selected (a
/// donut's hole, two clicks on one sample workbook's saved state).
fn source_grains(
    model: &SemanticModel,
    ws: &WorksheetSemantics,
    result: &[ResultColumn],
    fields: &[ActionField],
) -> Vec<SourceGrain> {
    let whole = [PaneGrain {
        pane: 0,
        dimensions: ws.grain.dimensions.clone(),
        mark: None,
        unstacked: false,
    }];
    let layers: Vec<&PaneGrain> = ws.grain.panes.iter().filter(|p| p.pane != 0).collect();
    let panes: Vec<&PaneGrain> = if !layers.is_empty() {
        layers
    } else if ws.grain.panes.is_empty() {
        whole.iter().collect()
    } else {
        ws.grain.panes.iter().collect()
    };
    panes
        .iter()
        .map(|pane| {
            let mut columns = Vec::new();
            let mut absent = Vec::new();
            for field in fields {
                let column = pane
                    .dimensions
                    .iter()
                    .filter(|id| {
                        model.instance(id).is_some_and(|i| {
                            i.field.as_ref() == Some(&field.id) && i.derivation == field.derivation
                        })
                    })
                    .find_map(|id| result.iter().find(|c| c.instance == *id));
                match column {
                    Some(c) => columns.push(SourceColumn {
                        field: field.id.clone(),
                        column: c.name.clone(),
                        value_type: c.value_type,
                    }),
                    None => absent.push(field.id.clone()),
                }
            }
            if !absent.is_empty() {
                columns.clear();
            }
            SourceGrain {
                pane: pane.pane,
                columns,
                absent,
                no_dimension: pane.dimensions.is_empty(),
            }
        })
        .collect()
}

/// Why the plan has no input for `action`'s selection on `target`, and the reason in words:
/// `None` for an action that is not an on-select filter action.
fn unserved_reason(
    model: &SemanticModel,
    action: &ActionInfo,
    target: &NodeId,
    shapes: &Result<Vec<ActionShape>, FieldsRefusal>,
) -> Option<(UnservedActionReason, String)> {
    let shapes = match shapes {
        Ok(shapes) => shapes,
        Err(refusal) => return refusal.reason().map(|r| (r, refusal.to_string())),
    };
    let fields = match shapes.as_slice() {
        [shape] => &shape.fields,
        _ => {
            return Some(
                shape_filters(model, action, target, shapes)
                    .err()
                    .unwrap_or_else(|| {
                        (
                            UnservedActionReason::Unread,
                            "the plan has no input for the action on the target".to_owned(),
                        )
                    }),
            );
        }
    };
    let Some(ws) = model.worksheet(target) else {
        return Some((
            UnservedActionReason::Unread,
            format!("the target {target} is not a worksheet"),
        ));
    };
    if let Some(field) = fields
        .iter()
        .find(|f| !ws.datasources.contains(&f.datasource))
    {
        return Some((
            UnservedActionReason::DifferentSource,
            format!(
                "the field {} the action filters on is not in the target's data sources",
                field.id
            ),
        ));
    }
    let held = ws
        .filters
        .iter()
        .filter_map(|id| model.filter(id))
        .find(|f| f.drivers.actions.contains(&action.id) && !stale(model, f, fields));
    if let Some(filter) = held {
        let why =
            input_refusal(model, filter).unwrap_or("it is not on the fields the action filters on");
        return Some((
            UnservedActionReason::TargetFilter,
            format!("the target's filter {} for the action: {why}", filter.id),
        ));
    }
    if !matches!(
        action.clearing,
        Some(ActionClearing::ShowAll | ActionClearing::KeepFiltered)
    ) {
        return Some((
            UnservedActionReason::Clearing,
            "the action does not show all values on clearing and the target saved no filter \
             for it: the saved state's filter is not known"
                .to_owned(),
        ));
    }
    Some((
        UnservedActionReason::Unread,
        "the plan has no input for the action on the target".to_owned(),
    ))
}

/// `module` with every state that selects marks for `input` (an [`unserved_action_input`])
/// unserved, by `construct` (`unservedAction:<reason>`): each served variant's cases gain the
/// test that the input keeps every row, and an unserved variant before every other unserved
/// one takes the states in which it does not.
pub(crate) fn unserve_selection(module: &mut QueryModule, input: &str, construct: &str) {
    if module.inputs.iter().any(|i| i.input == input) {
        return;
    }
    module.inputs.push(ModuleInput {
        input: input.to_owned(),
        effect: ParameterEffectKind::Shape,
    });
    module.inputs.sort_by(|a, b| a.input.cmp(&b.input));
    let kept = |outcome| InputTest::KeepsAll {
        input: input.to_owned(),
        outcome,
    };
    let mut variants = Vec::new();
    let mut unserved = vec![QueryVariant::Unserved {
        when: vec![VariantCase {
            tests: vec![kept(false)],
        }],
        constructs: vec![construct.to_owned()],
    }];
    for variant in std::mem::take(&mut module.variants) {
        match variant {
            v @ QueryVariant::Empty { .. } => variants.push(v),
            QueryVariant::Served {
                mut when,
                template,
                result,
            } => {
                if when.is_empty() {
                    when.push(VariantCase { tests: Vec::new() });
                }
                for case in &mut when {
                    case.tests.push(kept(true));
                }
                variants.push(QueryVariant::Served {
                    when,
                    template,
                    result,
                });
            }
            v @ QueryVariant::Unserved { .. } => unserved.push(v),
        }
    }
    variants.extend(unserved);
    module.variants = variants;
    module.status = ModuleStatus::Partial;
}

/// Each target's module of `unserved` (and its totals' modules) with the selections of the
/// action unserved ([`unserve_selection`]), and the input of each in `inputs`, kept sorted by
/// id.
pub(crate) fn add_unserved_selections(
    unserved: &[UnservedAction],
    worksheets: &mut [WorksheetPlan],
    inputs: &mut Vec<PlanInput>,
) {
    for entry in unserved {
        let construct = b::UNSERVED_ACTION.member(entry.reason.as_str());
        let construct = construct.name();
        for target in &entry.targets {
            let input = unserved_action_input(target, &entry.action);
            let Some(plan) = worksheets.iter_mut().find(|w| w.worksheet == *target) else {
                continue;
            };
            if let Some(module) = &mut plan.module {
                unserve_selection(module, &input, construct);
            }
            for total in &mut plan.totals {
                if let Some(module) = &mut total.module {
                    unserve_selection(module, &input, construct);
                }
            }
        }
    }
    for input in unserved_inputs(unserved) {
        if !inputs.iter().any(|i| i.id() == input.id()) {
            inputs.push(input);
        }
    }
    inputs.sort_by(|a, b| a.id().cmp(b.id()));
}

/// The input of each target of `unserved` (its [`unserved_action_input`]): a filter whose
/// state is `all` while nothing is selected, set by the action on the target.
pub(crate) fn unserved_inputs(unserved: &[UnservedAction]) -> Vec<PlanInput> {
    unserved
        .iter()
        .flat_map(|u| {
            u.targets.iter().map(|target| PlanInput::Filter {
                id: unserved_action_input(target, &u.action),
                caption: u.caption.clone(),
                shape: FilterShape::Tuples,
                value_types: Vec::new(),
                source: FilterSource::Action {
                    actions: vec![u.action.clone()],
                    worksheet: target.clone(),
                },
                default: FilterPredicate::All,
            })
        })
        .collect()
}

/// Whether `filter` is on a generated action field built from other fields than `fields`, the
/// fields the action filters on now ([`generated_fields`]): a filter Tableau left on a target
/// when the action's fields changed, which the action no longer sets (assumed:
/// `docs/spikes/filters.md`, ninth pass). What the action then does on the target is not shown
/// (`staleActionField`, [`holds_stale`]).
fn stale(model: &SemanticModel, filter: &FilterInfo, fields: &[ActionField]) -> bool {
    let Some(generated) = filter.field.field.as_ref().and_then(|f| model.field(f)) else {
        return false;
    };
    generated.kind == FieldKind::ActionFilter
        && generated_fields(model, generated, fields).is_none()
}

/// Whether `filter` is a stale filter ([`stale`]) of an action it names beside a current one: one
/// on a generated action field that the fields of none of the action's sources ([`action_shapes`])
/// now build, on a target that also holds a filter of the action on a field one of them builds. The action sets the current filter and
/// not the stale one. A stale filter alone on its target is not one: what the action does with it
/// is the existing reading.
pub(crate) fn stale_action_filter(model: &SemanticModel, filter: &FilterInfo) -> bool {
    let FilterScope::Worksheet { worksheet } = &filter.scope else {
        return false;
    };
    filter.drivers.actions.iter().any(|id| {
        let Some(shapes) = model
            .actions
            .iter()
            .find(|a| a.id == *id)
            .and_then(|action| action_shapes(model, action).ok())
        else {
            return false;
        };
        let built = |g: &Field| {
            g.kind == FieldKind::ActionFilter
                && shapes
                    .iter()
                    .any(|s| generated_fields(model, g, &s.fields).is_some())
        };
        filter
            .field
            .field
            .as_ref()
            .and_then(|f| model.field(f))
            .is_some_and(|g| g.kind == FieldKind::ActionFilter && !built(g))
            && model.filters.iter().any(|other| {
                other.id != filter.id
                    && matches!(&other.scope, FilterScope::Worksheet { worksheet: w } if w == worksheet)
                    && other.drivers.actions.contains(id)
                    && other
                        .field
                        .field
                        .as_ref()
                        .and_then(|f| model.field(f))
                        .is_some_and(built)
            })
    })
}

/// Whether the target `ws` holds a stale filter of `action` ([`stale`]), which `fields` (the
/// fields the action filters on now) no longer build.
pub(crate) fn holds_stale(
    model: &SemanticModel,
    ws: &WorksheetSemantics,
    action: &ActionInfo,
    fields: &[ActionField],
) -> bool {
    ws.filters
        .iter()
        .filter_map(|id| model.filter(id))
        .any(|f| f.drivers.actions.contains(&action.id) && stale(model, f, fields))
}

/// What an action filter keeps in the workbook's saved state: a saved selection of none keeps
/// no row; with no saved selection, what its actions do when the selection is cleared (show
/// all values: every row; exclude all values: none; keep the last selection: every row, the
/// state before any selection). A saved selection of members is refused: the semantic IR does
/// not say which derivation of the source field its members are values of.
///
/// # Errors
///
/// A filter that is not a member selection, a saved selection of members, an action whose
/// clearing option is not known, and actions with different clearing options.
pub(crate) fn clearing_keeps(
    model: &SemanticModel,
    filter: &FilterInfo,
    deviation: Option<Deviation>,
) -> Result<Option<FilterPredicate>, Refusal> {
    let refuse = |why: &str| Err((b::ACTION_FILTER.raise(), why.to_owned()));
    let FilterKind::Members { mode, .. } = &filter.kind else {
        return refuse("an action filter that is not a member selection");
    };
    match mode {
        MemberMode::None => Ok(Some(FilterPredicate::Empty)),
        MemberMode::Include | MemberMode::Exclude => refuse(
            "a saved selection of an action filter: the semantic IR does not say which \
             derivation of the source field its members are values of",
        ),
        MemberMode::All => {
            let mut clearing = None;
            for id in &filter.drivers.actions {
                let action = model.actions.iter().find(|a| a.id == *id);
                let Some(c) = action.and_then(|a| a.clearing) else {
                    return refuse("an action whose clearing option is not known");
                };
                if clearing.is_some_and(|prev| prev != c) {
                    return refuse("actions with different clearing options set the filter");
                }
                clearing = Some(c);
            }
            let inverted = deviation == Some(Deviation::ActionClearingInverted);
            Ok(match (clearing, inverted) {
                (Some(ActionClearing::ExcludeAll), false)
                | (Some(ActionClearing::ShowAll), true) => Some(FilterPredicate::Empty),
                _ => None,
            })
        }
    }
}

/// What the kind a state of an action input wrote ([`super::state_kind`]) keeps, over values
/// of `types` (one per field of the action), normalised: the state itself.
///
/// # Errors
///
/// A kind no state of an action input writes, and a member that is not a value of its type.
pub(crate) fn written_keeps(
    kind: &FilterKind,
    types: &[ScalarType],
) -> Result<FilterPredicate, String> {
    let value = |raw: &str, t: ScalarType| -> Result<Literal, String> {
        if raw == "%null%" {
            return Ok(Literal::Null);
        }
        member_literal(raw, t).ok_or_else(|| format!("member {raw} cannot be read as {t:?}"))
    };
    let first = *types
        .first()
        .ok_or_else(|| "an action input over no field".to_owned())?;
    let list = |members: &[String]| -> Result<Vec<Literal>, String> {
        members.iter().map(|raw| value(raw, first)).collect()
    };
    let state = match kind {
        FilterKind::Members { ranges, .. } if !ranges.is_empty() => {
            return Err("an action input's state with ranges of members".to_owned());
        }
        FilterKind::Members { mode, members, .. } => match mode {
            MemberMode::All => FilterPredicate::All,
            MemberMode::None => FilterPredicate::Empty,
            MemberMode::Include => FilterPredicate::members(list(members)?),
            MemberMode::Exclude => FilterPredicate::not_members(list(members)?),
        },
        FilterKind::Tuples { exclude: true, .. } => {
            return Err("an action input's state of excluded tuples".to_owned());
        }
        FilterKind::Tuples { tuples, .. } => {
            let mut rows = Vec::new();
            for tuple in tuples {
                if tuple.len() != types.len() {
                    return Err("a tuple of another width than the action's fields".to_owned());
                }
                rows.push(
                    tuple
                        .iter()
                        .zip(types)
                        .map(|(raw, t)| value(raw, *t))
                        .collect::<Result<Vec<_>, _>>()?,
                );
            }
            FilterPredicate::tuples(Vec::new(), rows)
        }
        _ => return Err("a kind no state of an action input writes".to_owned()),
    };
    dax::normalised(&state)
}
