//! Where each field a worksheet's tooltip shows comes from in its query's result.
//!
//! A tooltip shows the fields on the pane's tooltip shelf and the fields its text references.
//! Tableau renders each reference from the hovered mark's row of the summary data, so a field
//! has a value in the tooltip exactly where the query's row carries it:
//!
//! - a field on any shelf or marks-card channel of the view is a column of the summary data and
//!   of the result (the lost-field guard blocks a plan that would not return it), and G1 judges
//!   it like any other column;
//! - a reference only in the tooltip's text to a field on no shelf is not a column of the
//!   summary data: Tableau drops the whole line that holds it, label included;
//! - a parameter renders its value;
//! - a field written without a derivation (`[Region]`) renders the view's instance of it
//!   without one;
//! - over panes at different grains, a reference renders on a pane's marks only where that
//!   pane's grain carries the column (`GrainSet`); on the rows of a grain that leaves it null,
//!   Tableau drops the line.
//!
//! `docs/spikes/view-shape.md`, "Tooltips", has the evidence.

use rfm_ir::NodeId;
use rfm_ir::plan::{GrainSet, QueryPlan, ResultColumn, ResultSource};
use rfm_ir::semantic::{FieldKind, InstanceDerivation, Place, SemanticModel, WorksheetSemantics};
use rfm_ir::workbook::EncodingChannel;
use serde::Serialize;

/// Where a tooltip shows a field.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum TooltipPlace {
    /// The pane's tooltip shelf (a marks-card channel).
    Shelf,
    /// A reference in the pane's tooltip text.
    Text,
}

/// What a tooltip shows for one field on one pane's marks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum TooltipValue {
    /// The value of a result column on the mark's row.
    Column {
        /// The result column's name.
        name: String,
    },
    /// The parameter's value in the state of the dashboard; not a column of the result.
    Parameter {
        /// The parameter's field.
        parameter: NodeId,
    },
    /// A field on no shelf of the view: not a column of the summary data, and Tableau drops
    /// the line that references it.
    NotOnView,
    /// A column of the result that the pane's grain leaves null: Tableau drops the line on this
    /// pane's marks.
    NotOnPane {
        /// The result column's name.
        name: String,
    },
    /// The reference does not resolve to a field.
    Unresolved,
}

/// One field of one pane's tooltip.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TooltipField {
    /// The pane, by index in document order (0 is the marks card for all panes).
    pub pane: usize,
    /// Where the tooltip shows it.
    pub place: TooltipPlace,
    /// The reference as written.
    pub reference: String,
    /// The column instance it resolves to, if any.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub instance: Option<NodeId>,
    /// What the tooltip shows for it.
    pub value: TooltipValue,
}

/// The fields of every pane's tooltip of a worksheet, with where each value comes from in
/// `query`'s result, in the order of the worksheet's usages. A pane that a view of several
/// panes does not draw (the marks card for all panes, when there are others) is left out
/// where the query has grains.
#[must_use]
pub fn tooltip_fields(
    model: &SemanticModel,
    ws: &WorksheetSemantics,
    query: &QueryPlan,
) -> Vec<TooltipField> {
    let mut out = Vec::new();
    for usage in &ws.usages {
        let (pane, place) = match usage.place {
            Place::Encoding {
                pane,
                channel: EncodingChannel::Tooltip,
            } => (pane, TooltipPlace::Shelf),
            Place::Tooltip { pane } => (pane, TooltipPlace::Text),
            _ => continue,
        };
        let grain = if query.grains.is_empty() {
            None
        } else {
            match query.grains.iter().find(|g| g.panes.contains(&pane)) {
                Some(g) => Some(g),
                None => continue,
            }
        };
        let field = &usage.field;
        let value = match column_of(model, query, field.instance.as_ref(), field.field.as_ref()) {
            Some(column) if carried(query, grain, column) => TooltipValue::Column {
                name: column.name.clone(),
            },
            Some(column) => TooltipValue::NotOnPane {
                name: column.name.clone(),
            },
            None => match field.field.as_ref().and_then(|f| model.field(f)) {
                Some(f) if f.kind == FieldKind::Parameter => TooltipValue::Parameter {
                    parameter: f.id.clone(),
                },
                Some(_) => TooltipValue::NotOnView,
                None => TooltipValue::Unresolved,
            },
        };
        out.push(TooltipField {
            pane,
            place,
            reference: field.reference.name.clone(),
            instance: field.instance.clone(),
            value,
        });
    }
    out
}

/// The result column of an instance, or, for a reference written without a derivation, of the
/// view's instance of its field without one.
fn column_of<'q>(
    model: &SemanticModel,
    query: &'q QueryPlan,
    instance: Option<&NodeId>,
    field: Option<&NodeId>,
) -> Option<&'q ResultColumn> {
    let visible = |c: &&ResultColumn| !matches!(c.source, ResultSource::Grain);
    if let Some(id) = instance
        && let Some(column) = query
            .result
            .iter()
            .filter(visible)
            .find(|c| &c.instance == id)
    {
        return Some(column);
    }
    if let Some(id) = instance
        && let Some(column) = query.result.iter().find(|c| match &c.source {
            ResultSource::MeasureValues { members } => members.iter().any(|m| &m.instance == id),
            _ => false,
        })
    {
        return Some(column);
    }
    let bare = instance
        .and_then(|id| model.instance(id))
        .is_none_or(|i| i.derivation == InstanceDerivation::None);
    let field = field?;
    if !bare {
        return None;
    }
    query.result.iter().filter(visible).find(|c| {
        model.instance(&c.instance).is_some_and(|i| {
            i.field.as_ref() == Some(field) && i.derivation == InstanceDerivation::None
        })
    })
}

/// Whether a grain's rows carry a result column; every row does in a query without grains.
fn carried(query: &QueryPlan, grain: Option<&GrainSet>, column: &ResultColumn) -> bool {
    let Some(grain) = grain else {
        return true;
    };
    let layered = query
        .grains
        .iter()
        .any(|g| g.measure_names.is_some() || g.measure_values);
    // The layer of Measure Values computes every member but holds only those it draws.
    let drawn_elsewhere = grain.measure_values && grain.absent.contains(&column.name);
    match &column.source {
        ResultSource::GroupBy { column: c } => {
            grain.group_by.contains(c) && !grain.absent.contains(&column.name)
        }
        ResultSource::Measure { name } => grain.measures.contains(name) && !drawn_elsewhere,
        ResultSource::TableCalc { name } => {
            !drawn_elsewhere
                && query
                    .table_calcs
                    .iter()
                    .find(|t| &t.name == name)
                    .is_none_or(|t| t.measure.is_empty() || grain.measures.contains(&t.measure))
        }
        ResultSource::Parameter { .. } => true,
        ResultSource::MeasureNames => {
            !layered || grain.measure_names.is_some() || grain.measure_values
        }
        ResultSource::MeasureValues { .. } => !layered || grain.measure_values,
        ResultSource::Grain => false,
    }
}
