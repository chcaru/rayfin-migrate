//! The visual planner: turns each visible worksheet into a [`WorksheetPlan`] — the table of
//! panes, the layers of marks with their channels, order, axes, labels, tooltips, reference
//! lines and colour, shape and size assignments — from the source IR and the semantic model.
//!
//! [`plan`] works offline: when the workbook leaves a mark type "Automatic" it takes the type
//! from Tableau's report in an oracle capture if one is given, and otherwise infers it by
//! Tableau's rule, recording which ([`rfm_ir::visual::MarkSource`]). [`compare`] measures a
//! plan against the report. Diagnostics use the `VIS` codes of [`codes`].

mod compare;
mod context;
mod infer;
mod layers;
mod order;
mod refline;
mod report;
mod style;
mod table;
mod text;

pub mod codes;

pub use refline::{LostLine, lost_reference_lines};
pub use style::{measure_member_format, measure_values_cell_format};

use std::collections::{BTreeMap, BTreeSet};

use rfm_ir::oracle::OracleCapture;
use rfm_ir::semantic::{FieldKind, SemanticModel};
use rfm_ir::visual::{
    Channel, Feature, Layer, MarkType, PaneGrid, TablePlan, TooltipMode, VISUAL_SCHEMA_VERSION,
    VisualPlans, WorksheetPlan,
};
use rfm_ir::workbook::{Workbook, Worksheet};
use rfm_ir::{Diagnostic, Diagnostics, NodeId, SupportLevel};
use serde::Serialize;

pub use compare::{compare, report_status};

use context::Cx;

/// Plans every visible worksheet of a workbook.
///
/// With a capture, "Automatic" mark types are taken from Tableau's report of each worksheet;
/// without one (or for a worksheet the capture lacks), they are inferred by rule.
#[must_use]
pub fn plan(
    workbook: &Workbook,
    model: &SemanticModel,
    capture: Option<&OracleCapture>,
) -> VisualPlans {
    let mut diagnostics = Diagnostics::new();
    let mut worksheets = Vec::new();
    for ws in &workbook.worksheets {
        let Some(sem) = model.worksheet(&ws.id) else {
            diagnostics.push(
                Diagnostic::error(
                    codes::MISSING_SEMANTICS,
                    format!("worksheet {} has no semantics and is not planned", ws.name),
                )
                .with_node(ws.id.clone())
                .with_support(SupportLevel::Unsupported),
            );
            continue;
        };
        if !sem.visibility.visible {
            diagnostics.push(
                Diagnostic::info(
                    codes::HIDDEN_WORKSHEET,
                    format!("worksheet {} is not visible and is not planned", ws.name),
                )
                .with_node(ws.id.clone()),
            );
            continue;
        }
        let mut cx = Cx::new(workbook, model, ws, sem);
        let plan = plan_worksheet(&mut cx, ws, capture);
        for diagnostic in cx.diagnostics {
            diagnostics.push(diagnostic);
        }
        worksheets.push(plan);
    }
    worksheets.sort_by(|a, b| a.id.cmp(&b.id));
    VisualPlans {
        schema_version: VISUAL_SCHEMA_VERSION,
        workbook: workbook.id.clone(),
        worksheets,
        diagnostics,
    }
}

fn plan_worksheet(
    cx: &mut Cx<'_>,
    ws: &Worksheet,
    capture: Option<&OracleCapture>,
) -> WorksheetPlan {
    let table = table::plan_table(cx);
    let (_, spec) = report::find(capture, &ws.name);
    let layers = layers::plan_layers(cx, &table, spec);

    let is_generated = |e: &table::ShelfEntry| {
        matches!(
            cx.kind(&e.field),
            Some(FieldKind::GeneratedLatitude | FieldKind::GeneratedLongitude)
        )
    };
    let generated = table.all().any(is_generated);
    let only_generated = generated && table.all().all(is_generated);
    let geometry = layers
        .iter()
        .any(|l| l.channels.iter().any(|c| c.channel == Channel::Geometry));
    let filled = layers.iter().any(|l| l.mark == MarkType::FilledMap);
    if generated || geometry || filled {
        cx.report(
            Feature::Maps,
            SupportLevel::Unsupported,
            Diagnostic::error(codes::MAP, "the worksheet is a geographic map")
                .with_node(ws.id.clone()),
        );
    }
    // Tableau draws polygons on latitude and longitude over a map; elsewhere they plan as marks.
    let on_map = generated || table.all().any(|e| authored_coordinate(cx, &e.field));
    if on_map && layers.iter().any(|l| l.mark == MarkType::Polygon) {
        cx.report(
            Feature::Marks,
            SupportLevel::Unsupported,
            Diagnostic::error(
                codes::UNSUPPORTED_MARK,
                "polygons on latitude and longitude are drawn on a map, which cannot be planned yet",
            )
            .with_node(ws.id.clone()),
        );
    }

    let axes: Vec<_> = layers.iter().map(|l| l.axis.clone()).collect();
    let mut grid = table::grid(&table, &axes);
    if only_generated {
        leave_out_all_layers_card(&layers, &mut grid);
    }
    let orders = order::plan_orders(cx, &table, &layers);
    let reference_lines = refline::plan_reference_lines(cx);
    let title = ws.title.as_ref().map(|t| {
        cx.use_feature(Feature::Title);
        text::template(cx, t, Feature::Title, &ws.id)
    });
    if !ws.annotations.is_empty() {
        layers::left_out(
            cx,
            Feature::Annotations,
            codes::ANNOTATIONS,
            "annotations",
            &ws.id,
        );
    }
    if ws.forecast.is_some() {
        layers::left_out(cx, Feature::Forecast, codes::FORECAST, "a forecast", &ws.id);
    }
    // The data plan's query is the marks (Tableau's summary data lists no total row).
    if !cx.sem.grand_totals.is_none() || !ws.subtotals.is_empty() {
        layers::left_out(
            cx,
            Feature::Totals,
            codes::TOTALS,
            "a grand total or subtotal",
            &ws.id,
        );
    }
    let (support, features) = cx.support();
    WorksheetPlan {
        id: ws.id.clone(),
        name: ws.name.clone(),
        support,
        features,
        title,
        table: TablePlan {
            rows: table.plan_rows,
            columns: table.plan_columns,
            grid,
            measure_fold: table.measure_fold,
            background: table::background(&ws.style),
        },
        layers,
        orders,
        reference_lines,
        tooltip_mode: TooltipMode::from_workbook(ws.tooltip_mode.as_deref()),
    }
}

/// Whether the author gives a field a latitude or longitude role (`[Geographical].[Latitude]`).
fn authored_coordinate(cx: &Cx<'_>, field: &rfm_ir::visual::FieldUse) -> bool {
    cx.field(field)
        .and_then(|f| f.geographic_role.as_deref())
        .and_then(|r| r.trim().strip_prefix("[Geographical].["))
        .and_then(|r| r.strip_suffix(']'))
        .is_some_and(|a| a.eq_ignore_ascii_case("latitude") || a.eq_ignore_ascii_case("longitude"))
}

/// Leaves a map's marks card for all layers out of every cell. On a worksheet whose shelves hold
/// only Tableau's generated coordinates, with map layers (cards on no axis), the first card in
/// document order is that card: it holds only fields every layer holds too (on all 59 such
/// worksheets of the census), and Tableau draws no marks of its own for it.
fn leave_out_all_layers_card(layers: &[Layer], grid: &mut PaneGrid) {
    let Some((all, others)) = layers.split_first() else {
        return;
    };
    fn fields(l: &Layer) -> BTreeSet<&NodeId> {
        l.channels.iter().map(|c| &c.field.instance).collect()
    }
    let own = fields(all);
    if all.axis.is_some() || others.is_empty() || others.iter().any(|l| !own.is_subset(&fields(l)))
    {
        return;
    }
    for cell in &mut grid.cells {
        if cell.layers.iter().any(|&i| i != all.index) {
            cell.layers.retain(|&i| i != all.index);
        }
    }
}

/// Counts over the plans of one workbook, for summaries. Names only codes, levels, features
/// and mark types.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Summary {
    /// Worksheets planned.
    pub worksheets: usize,
    /// Worksheets not planned, because hidden or without semantics.
    pub not_planned: usize,
    /// Worksheets by support level.
    pub support: BTreeMap<String, usize>,
    /// Worksheets by feature that is unsupported in them.
    pub unsupported_features: BTreeMap<String, usize>,
    /// Worksheets by feature that is approximate in them.
    pub approximate_features: BTreeMap<String, usize>,
    /// Layers.
    pub layers: usize,
    /// Layers by mark type.
    pub marks: BTreeMap<String, usize>,
    /// Layers by mark source.
    pub mark_sources: BTreeMap<String, usize>,
    /// Diagnostics by code.
    pub diagnostics: BTreeMap<String, usize>,
}

fn name_of<T: Serialize>(value: &T) -> String {
    match serde_json::to_value(value) {
        Ok(serde_json::Value::String(s)) => s,
        _ => String::new(),
    }
}

/// Counts over a workbook's plans.
#[must_use]
pub fn summarize(plans: &VisualPlans) -> Summary {
    let mut summary = Summary {
        worksheets: plans.worksheets.len(),
        ..Summary::default()
    };
    for plan in &plans.worksheets {
        *summary.support.entry(name_of(&plan.support)).or_default() += 1;
        for feature in &plan.features {
            let bucket = match feature.support {
                SupportLevel::Unsupported => &mut summary.unsupported_features,
                SupportLevel::Approximate => &mut summary.approximate_features,
                SupportLevel::Exact => continue,
            };
            *bucket.entry(name_of(&feature.feature)).or_default() += 1;
        }
        for layer in &plan.layers {
            summary.layers += 1;
            *summary
                .marks
                .entry(layer.mark.as_str().to_owned())
                .or_default() += 1;
            *summary
                .mark_sources
                .entry(name_of(&layer.mark_source))
                .or_default() += 1;
        }
    }
    for diagnostic in plans.diagnostics.iter() {
        if diagnostic.code == codes::HIDDEN_WORKSHEET || diagnostic.code == codes::MISSING_SEMANTICS
        {
            summary.not_planned += 1;
        }
        *summary
            .diagnostics
            .entry(diagnostic.code.as_str().to_owned())
            .or_default() += 1;
    }
    summary
}
