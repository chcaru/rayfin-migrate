//! A worksheet's visual plan lowered to the component library's chart grammar ([`ChartSpec`]),
//! or the constructs that block it.
//!
//! The rules mirror what the library's grammar accepts (`packages/kit/src/grammar/compile.ts`):
//! anything it would reject becomes a [`Blocker`] here, so that the app draws a labelled
//! placeholder instead of a chart that fails at run time. A sheet that only single reference lines
//! at a total or a date block is drawn without them ([`Lowered::omissions`]).

use std::collections::{BTreeMap, BTreeSet};

use rfm_ir::app::{
    AxisSpec, AxisTicks, Blocker, ChartSpec, ColorSpec, Construct, DividerEdges, DividerShelf,
    DividerSpec, FieldUseSpec, HeaderSort, HeaderSpec, LabelMarksSpec, LayerSpec, LegendChannel,
    LinePattern, LineStyleSpec, MarkTextPart, MarkTextStyle, MeasureMemberSpec, MeasureValuesSpec,
    QueryFieldType, Ramp, ReferenceFunction, ReferenceSpec, ReferenceValueSpec, ScaleModule,
    ShelfItem, SortAggregate, StackSpec, TextAlign, TickUnit,
};
use rfm_ir::gates::temporal::{parse_date, parse_date_time};
use rfm_ir::plan::{DayOfWeek, MeasureValuesMember};
use rfm_ir::semantic::{
    AggregateFunction, DatePart, FieldKind, InstanceDerivation, SemanticModel, ViewRole,
};
use rfm_ir::visual::{
    AxisPlan, AxisRange, AxisScale, Channel, ColorCombination, ColorScheme, Direction, FieldUse,
    LabelMarks, Layer, LineFormat, MarkType, MeasureFold, OrderSource, Ordering, RangeScope,
    ReferenceAggregate, ReferenceLinePlan, ReferenceStyle, ReferenceValue, ShelfKind, ShelfPlan,
    TemplatePart, ValueFormat, WorksheetPlan,
};
use rfm_ir::workbook::style::ColorPalette;
use rfm_ir::workbook::{ConnectionClass, DataType, FieldRef, Workbook};
use rfm_ir::{Diagnostic, NodeId, SupportLevel};
use rfm_visual::LostLine;

use crate::codes;
use crate::data::PlannedQuery;
use crate::fields::{
    QueryFields, display_name, measure_alias, member_name, tableau_id, tooltip_label,
};
use crate::literal;
use crate::names::{Namespace, camel, kebab};

/// The color the library gives marks without one (`DEFAULT_MARK_COLOR`).
const DEFAULT_MARK_COLOR: &str = "#4e79a7";

/// The color of the field labels in Tableau's default tooltip (its rendered views: `#757575` on
/// most, `#787878` on some, within the gates' color tolerance of each other).
const DEFAULT_TOOLTIP_LABEL_COLOR: &str = "#757575";

struct TableauRamp {
    name: &'static str,
    diverging: bool,
    colors: &'static [&'static str],
}

include!("../data/tableau-palettes/ramps.rs");

/// Fills existing format slots for saved Measure Values members on a sheet with no drawn totals.
pub(super) fn fill_measure_value_formats(
    workbook: &Workbook,
    model: &SemanticModel,
    plan: &WorksheetPlan,
    fields: &QueryFields,
    chart: &mut ChartSpec,
) {
    let Some(fold) = &plan.table.measure_fold else {
        return;
    };
    let (Some(value), Some(spec)) = (&fold.values, &mut chart.measure_values) else {
        return;
    };
    let shared = workbook
        .worksheets
        .iter()
        .find(|ws| ws.id == plan.id)
        .and_then(|ws| rfm_visual::measure_values_cell_format(ws, &tableau_id(model, value)));
    let all_whole =
        shared.is_none() && fold.measures.iter().all(|m| whole_measure_result(model, m));
    if shared.is_none() && !all_whole {
        return;
    }

    // The automatic rule is only established where the value also labels a mark.
    let layers = &chart.layers;
    let labelled = |key: &str| {
        layers.iter().any(|layer| {
            !layer.labels_hidden
                && layer.label_text.as_ref().map_or_else(
                    || layer.label.iter().any(|field| field.field == key),
                    |parts| {
                        parts.iter().any(|part| {
                            matches!(part, MarkTextPart::Field { field, .. } if field.field == key)
                        })
                    },
                )
        })
    };
    let shared_labelled = spec.values.as_deref().is_some_and(labelled);
    for measure in &fold.measures {
        let Some(member) = spec
            .members
            .iter_mut()
            .find(|m| m.instance == measure.instance && m.tableau_format.is_none())
        else {
            continue;
        };
        if let Some(format) = &shared {
            member.tableau_format = Some(format.clone());
        } else if shared_labelled || fields.key(&measure.instance).is_some_and(labelled) {
            member.tableau_format = Some("n#,##0;-#,##0".to_owned());
        }
    }
}

fn whole_measure_result(model: &SemanticModel, measure: &FieldUse) -> bool {
    model
        .field(&measure.field)
        .is_some_and(|field| field.datatype == Some(DataType::Integer))
        && model.instance(&measure.instance).is_some_and(|instance| {
            !instance.has_quick_table_calc()
                && matches!(
                    instance.derivation,
                    InstanceDerivation::None
                        | InstanceDerivation::UserAggregate
                        | InstanceDerivation::Aggregate {
                            function: AggregateFunction::Sum
                                | AggregateFunction::Min
                                | AggregateFunction::Max
                                | AggregateFunction::Count
                                | AggregateFunction::CountD,
                        }
                )
        })
}

/// What lowering needs about one sheet.
pub struct Sheet<'a> {
    /// The semantic model.
    pub model: &'a SemanticModel,
    /// The sheet's visual plan.
    pub plan: &'a WorksheetPlan,
    /// The fields of the sheet's query.
    pub fields: &'a QueryFields,
    /// The sheet's query module.
    pub query: &'a str,
    /// The sheet's module file, where scales no legend shows are declared.
    pub file: &'a str,
    /// The Tableau ids of the fields whose color legend some dashboard zone shows.
    pub legends: &'a BTreeSet<String>,
    /// The palettes the workbook defines (`<preferences>`).
    pub palettes: &'a [ColorPalette],
    /// The workbook, for the sheet's style and Measure Names' aliases.
    pub workbook: &'a Workbook,
    /// The grain field's key and the planned query, when the query returns the panes' grains
    /// as one result.
    pub grain: Option<(&'a str, &'a PlannedQuery)>,
    /// The wired Measure Names query's Measure Values members, in drawing order.
    pub measure_members: Option<&'a [MeasureValuesMember]>,
    /// The fields of the values that order headers, which the query returns because its rows
    /// do not give them ([`rfm_ir::plan::OrderValue`]).
    pub order_values: &'a [OrderField],
    /// The parameters that are app inputs, by their field in the model: what mark text shows
    /// of each.
    pub parameters: &'a BTreeMap<rfm_ir::NodeId, crate::zones::InputText>,
    /// The parameters that are no app input, by their field in the model: their saved value as
    /// Tableau shows it, which mark text writes as text.
    pub constants: &'a BTreeMap<rfm_ir::NodeId, String>,
    /// A map at the author's own coordinates: its latitude and longitude, which the plan drawn
    /// has taken off the shelves and Tableau's default tooltip lists as it lists a shelf's axes.
    pub coordinates: Option<[&'a FieldUse; 2]>,
    /// Drawn as a map: its marks are placed by coordinates the plan drawn has taken off the
    /// shelves.
    pub map: bool,
    /// It has a query.
    pub planned: bool,
    /// The reference lines of its worksheet that the visual plan leaves out.
    pub lost_lines: &'a [LostLine],
}

/// A field of the query holding the value that orders a header's members, the same on every row
/// of a member ([`rfm_ir::plan::OrderValue`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrderField {
    /// The field's key.
    pub key: String,
    /// The header's column instance.
    pub header: rfm_ir::NodeId,
    /// The column instance of the field the header is sorted by.
    pub using: rfm_ir::NodeId,
    /// The headers enclosing it whose combination it is ordered within, outermost first; empty
    /// for the whole view.
    pub enclosing: Vec<rfm_ir::NodeId>,
}

/// The instance with its pill swapped: a discrete pill (`:ok`) for a continuous one (`:qk`), or
/// the reverse.
fn swapped_aggregate(instance: &NodeId) -> Option<String> {
    let id = instance.as_str();
    [(":ok", ":qk"), (":qk", ":ok")]
        .iter()
        .find_map(|(from, to)| {
            let at = id.rfind(from)?;
            Some(format!("{}{to}{}", &id[..at], &id[at + from.len()..]))
        })
}

/// The instance with its pill swapped ([`swapped_aggregate`]), when that is an id.
pub(crate) fn swapped(instance: &NodeId) -> Option<NodeId> {
    swapped_aggregate(instance).and_then(|id| NodeId::parse(&id).ok())
}

/// Whether two instances are the same aggregate, as a discrete or a continuous pill.
fn same_aggregate(a: &NodeId, b: &NodeId) -> bool {
    a == b || swapped_aggregate(a).as_deref() == Some(b.as_str())
}

/// The placeholder of a tooltip template that stands for Tableau's default tooltip.
const ALL_FIELDS: &str = "All Fields";

/// The entry of a manual order that places the members it does not list.
const ALL_OTHERS: &str = "%all%";

type Members = Vec<serde_json::Value>;

/// Members in a listed order, with the place of those the list leaves out.
struct MemberList {
    members: Members,
    /// The index in `members` before which the others go: its length for after them all.
    others_at: usize,
}

impl MemberList {
    fn complete(members: Members) -> Self {
        let others_at = members.len();
        Self { members, others_at }
    }

    /// The members before the others and, when the others are not last, those after them.
    fn split(mut self) -> (Option<Members>, Option<Members>) {
        let last = self.members.split_off(self.others_at);
        (
            (!self.members.is_empty()).then_some(self.members),
            (!last.is_empty()).then_some(last),
        )
    }
}

/// A template without its `<Sheet name="…" …>` markup (a worksheet Tableau draws inside the
/// tooltip, which the library does not draw), and the worksheets it named. The markup may hold
/// fields and placeholders in its filter; they are part of it.
fn without_tooltip_sheets(parts: &[TemplatePart]) -> (Vec<TemplatePart>, Vec<String>) {
    const OPEN: &str = "<Sheet name=\"";
    let mut out: Vec<TemplatePart> = Vec::new();
    let mut sheets: Vec<String> = Vec::new();
    // Inside the markup, and then whether inside a quoted attribute value.
    let mut inside: Option<bool> = None;
    for part in parts {
        let TemplatePart::Text { text, style } = part else {
            if inside.is_none() {
                out.push(part.clone());
            }
            continue;
        };
        let mut kept = String::new();
        let mut rest = text.as_str();
        while !rest.is_empty() {
            match inside.as_mut() {
                None => match rest.find(OPEN) {
                    Some(start) => {
                        kept.push_str(&rest[..start]);
                        rest = &rest[start + OPEN.len()..];
                        let end = rest.find('"').unwrap_or(rest.len());
                        sheets.push(rest[..end].to_owned());
                        rest = rest.get(end + 1..).unwrap_or("");
                        inside = Some(false);
                    }
                    None => {
                        kept.push_str(rest);
                        rest = "";
                    }
                },
                Some(quoted) => {
                    let mut end = None;
                    for (i, c) in rest.char_indices() {
                        match c {
                            '"' => *quoted = !*quoted,
                            '>' if !*quoted => {
                                end = Some(i);
                                break;
                            }
                            _ => {}
                        }
                    }
                    match end {
                        Some(i) => {
                            inside = None;
                            rest = &rest[i + 1..];
                        }
                        None => rest = "",
                    }
                }
            }
        }
        if !kept.is_empty() {
            out.push(TemplatePart::Text {
                text: kept,
                style: style.clone(),
            });
        }
    }
    (out, sheets)
}

/// A label or tooltip template without the lines that show a field `outside` the view, and those
/// fields. A label loses only the lines of a field that no longer exists, by the same rule.
/// Tableau's tooltip leaves out the whole line (its text included) of a field the view does not
/// hold, or that no longer exists (a placeholder of its reference), where a field in the view
/// with no value keeps its line with the value blank. Seen on seven workbooks; one view shows
/// exceptions (a line on its latest mark, and a line whose fields the view's own measure reads),
/// which are not modelled.
fn without_lines_outside_the_view(
    parts: &[TemplatePart],
    outside: impl Fn(&FieldUse) -> bool,
) -> (Vec<TemplatePart>, Vec<FieldUse>) {
    fn end_line(
        out: &mut Vec<TemplatePart>,
        line: &mut Vec<TemplatePart>,
        dropped: &mut bool,
        newline: Option<&rfm_ir::visual::TextStyle>,
    ) {
        if std::mem::take(dropped) {
            line.clear();
            if newline.is_none()
                && let Some(TemplatePart::Text { text, .. }) = out.last_mut()
                && text.ends_with('\n')
            {
                // The last line goes with the break before it.
                text.pop();
                if text.is_empty() {
                    out.pop();
                }
            }
            return;
        }
        out.append(line);
        if let Some(style) = newline {
            out.push(TemplatePart::Text {
                text: "\n".to_owned(),
                style: style.clone(),
            });
        }
    }
    let mut out = Vec::new();
    let mut line = Vec::new();
    let mut dropped = false;
    let mut fields = Vec::new();
    for part in parts {
        match part {
            TemplatePart::Text { text, style } => {
                for (i, piece) in text.split('\n').enumerate() {
                    if i > 0 {
                        end_line(&mut out, &mut line, &mut dropped, Some(style));
                    }
                    if !piece.is_empty() {
                        line.push(TemplatePart::Text {
                            text: piece.to_owned(),
                            style: style.clone(),
                        });
                    }
                }
            }
            TemplatePart::Field { field, .. } if outside(field) => {
                dropped = true;
                fields.push(field.clone());
            }
            TemplatePart::Placeholder { name, .. } if name.starts_with('[') => dropped = true,
            _ => line.push(part.clone()),
        }
    }
    end_line(&mut out, &mut line, &mut dropped, None);
    // Adjacent text of one style is one part, as the template had it.
    let mut merged: Vec<TemplatePart> = Vec::with_capacity(out.len());
    for part in out {
        if let (
            Some(TemplatePart::Text {
                text: last,
                style: last_style,
            }),
            TemplatePart::Text { text, style },
        ) = (merged.last_mut(), &part)
            && last_style == style
        {
            last.push_str(text);
            continue;
        }
        merged.push(part);
    }
    (merged, fields)
}

/// What a mark text is written with beside its template.
#[derive(Debug, Default, Clone, Copy)]
struct TextContext<'a> {
    /// The formats its fields are written in where they are not the fields' own.
    formats: &'a [ValueFormat],
    /// Whether a template with a value the app has none for is written without it (else not at
    /// all).
    reduce: bool,
    /// What `<All Fields>` stands for: Tableau's default tooltip.
    all_fields: Option<&'a [MarkTextPart]>,
    /// The measures of the other axes of the layer's dual axis that its own marks card does not
    /// hold: their lines are left out of its tooltip.
    other_axis: &'a [FieldUse],
    /// The label's base font, even if the workbook leaves it unset; absent for tooltips.
    label_font: Option<&'a MarkTextStyle>,
}

/// The colors of a scale: a categorical palette with assignments, or a continuous ramp.
enum Colors<'p> {
    Categorical {
        assignments: &'p [rfm_ir::visual::MemberAssignment],
        palette: Vec<String>,
    },
    Ramp(Ramp),
}

/// Whether a color is written #rrggbb.
fn is_hex_color(color: &str) -> bool {
    color.len() == 7 && color.starts_with('#') && color[1..].bytes().all(|b| b.is_ascii_hexdigit())
}

/// Names claimed across the app while lowering.
pub struct Names<'a> {
    /// Exported constants (query modules, scales).
    pub values: &'a mut Namespace,
    /// Module paths relative to `src/`.
    pub files: &'a mut Namespace,
}

/// The lowered sheet.
#[derive(Debug, Default)]
pub struct Lowered {
    /// The chart, when nothing but a layout blocks it.
    pub chart: Option<ChartSpec>,
    /// What blocks it.
    pub blockers: Vec<Blocker>,
    /// The reference lines it is drawn without. While it is lowered they are among the blockers.
    pub omissions: Vec<Blocker>,
    /// Color scales the chart declares.
    pub scales: Vec<ScaleModule>,
    /// The Tableau id of the field of each scale of one field (Measure Names too), by scale name.
    pub scale_fields: BTreeMap<String, String>,
    /// The fields marks are sized or shaped by: the channel, the query field's key and the
    /// field's Tableau id.
    pub mark_fields: Vec<(LegendChannel, String, String)>,
    /// Approximations and other findings.
    pub diagnostics: Vec<Diagnostic>,
}

struct Lowering<'s, 'a, 'n> {
    sheet: &'s Sheet<'a>,
    names: &'s mut Names<'n>,
    out: Lowered,
    /// Measure Values as the chart draws it, once lowered.
    measure_values: Option<MeasureValuesSpec>,
    /// The notes on the form of the lines in `out.omissions`.
    line_notes: Vec<Diagnostic>,
}

/// Lowers a sheet's plan; the title is set by the caller.
#[must_use]
pub fn lower(sheet: &Sheet<'_>, names: &mut Names<'_>) -> Lowered {
    let mut lowering = Lowering {
        sheet,
        names,
        out: Lowered::default(),
        measure_values: None,
        line_notes: Vec::new(),
    };
    let chart = lowering.chart();
    // Tableau draws a line on an axis: a sheet without one (a value card) lacks none.
    let table = &sheet.plan.table;
    let mut slots = table.rows.slots.iter().chain(&table.columns.slots);
    let has_axis = slots.any(|slot| !slot.axes.is_empty());
    let lost_lines = sheet.lost_lines.iter().filter(|_| has_axis || sheet.map);
    // A map has no axis for a line, and no place to say that one is missing.
    let (in_the_way, left_out): (Vec<_>, Vec<_>) =
        lost_lines.partition(|line| line.scale_only || sheet.map);
    for line in in_the_way {
        lowering.block(Construct::ReferenceLine, line.detail.clone());
    }
    let mut out = lowering.out;
    if sheet.planned && out.blockers == out.omissions {
        // Nothing else is in the way: the sheet is drawn without these lines.
        out.blockers.clear();
        out.diagnostics.retain(|d| !lowering.line_notes.contains(d));
    } else {
        out.omissions.clear();
    }
    if out.blockers.is_empty() {
        out.omissions
            .extend(left_out.into_iter().map(|line| Blocker {
                construct: Construct::ReferenceLine,
                detail: line.detail.clone(),
            }));
    }
    for line in &out.omissions {
        out.diagnostics.push(
            Diagnostic::warning(
                codes::REFERENCE_LEFT_OUT,
                format!(
                    "sheet `{}` is drawn without {}",
                    sheet.plan.name, line.detail
                ),
            )
            .with_support(SupportLevel::Unsupported)
            .with_node(sheet.plan.id.clone()),
        );
    }
    // A sheet refused only for where its marks go keeps its chart and scales: they are right,
    // and the legends beside it show them.
    let placed_only = out
        .blockers
        .iter()
        .all(|b| b.construct == Construct::Layout);
    if placed_only {
        out.chart = Some(chart);
    }
    if !out.blockers.is_empty() {
        if !placed_only {
            out.scales.clear();
        }
        let constructs: Vec<String> = out
            .blockers
            .iter()
            .map(|b| format!("{} ({})", b.construct.as_str(), b.detail))
            .collect();
        out.diagnostics.push(
            Diagnostic::warning(
                codes::SHEET_BLOCKED,
                format!(
                    "sheet `{}` is drawn as a placeholder: {}",
                    sheet.plan.name,
                    constructs.join("; ")
                ),
            )
            .with_support(SupportLevel::Unsupported)
            .with_node(sheet.plan.id.clone()),
        );
    }
    out
}

impl Lowering<'_, '_, '_> {
    fn block(&mut self, construct: Construct, detail: impl Into<String>) {
        let detail = detail.into();
        if !self
            .out
            .blockers
            .iter()
            .any(|b| b.construct == construct && b.detail == detail)
        {
            self.out.blockers.push(Blocker { construct, detail });
        }
    }

    fn note(&mut self, diagnostic: Diagnostic) {
        let diagnostic = diagnostic.with_node(self.sheet.plan.id.clone());
        if !self.out.diagnostics.contains(&diagnostic) {
            self.out.diagnostics.push(diagnostic);
        }
    }

    fn key(&self, field: &FieldUse) -> String {
        self.sheet
            .fields
            .key(&field.instance)
            .map_or_else(|| field.instance.as_str().to_owned(), str::to_owned)
    }

    fn title(&self, field: &FieldUse) -> String {
        self.sheet
            .fields
            .get(&field.instance)
            .map_or_else(|| self.key(field), |f| f.title.clone())
    }

    fn value_type(&self, field: &FieldUse) -> QueryFieldType {
        self.sheet
            .fields
            .get(&field.instance)
            .map_or(QueryFieldType::String, |f| f.value_type)
    }

    fn use_spec(&mut self, field: &FieldUse) -> FieldUseSpec {
        if field.continuous && self.value_type(field) == QueryFieldType::String {
            let title = self.title(field);
            self.block(
                Construct::Channel,
                format!("text field `{title}` used continuously"),
            );
        }
        FieldUseSpec {
            field: self.key(field),
            continuous: field.continuous,
        }
    }

    /// Refuses a layer whose marks have no axis to place them and several to a pane, sized: Tableau
    /// lays them out (a treemap, packed bubbles, a word cloud) and the library does not, so it
    /// would draw them all at the pane's centre. A square in a cell of headers is left drawn:
    /// Tableau draws it centred and sized when the headers hold one mark each (a calendar).
    /// A Gantt layer without an axis is refused for its shelves, sized or not, so its scales go:
    /// the library compiles none (`packages/kit/src/grammar/compile.ts`), and headers and sizes
    /// place no bar.
    fn check_layout(&mut self, layer: &Layer) {
        if self.sheet.map {
            return;
        }
        let table = &self.sheet.plan.table;
        let shelves = [&table.rows, &table.columns];
        if shelves
            .iter()
            .any(|s| s.slots.iter().any(|slot| !slot.axes.is_empty()))
        {
            return;
        }
        if layer.mark == MarkType::Gantt {
            self.block(
                Construct::Shelves,
                "no continuous field places the Gantt bars",
            );
            return;
        }
        let Some(size) = layer
            .channels
            .iter()
            .find(|c| c.channel == Channel::Size && c.field.continuous)
        else {
            return;
        };
        let headers: BTreeSet<&NodeId> = shelves
            .iter()
            .flat_map(|s| s.headers.iter().map(|h| &h.field.instance))
            .collect();
        if layer.detail.iter().all(|i| headers.contains(i)) {
            return;
        }
        let chart = match layer.mark {
            MarkType::Square if headers.is_empty() => "a treemap",
            MarkType::Circle => "packed bubbles",
            MarkType::Text => "a word cloud",
            _ => return,
        };
        let title = self.title(&size.field);
        self.block(
            Construct::Layout,
            format!("no layout for this chart: {chart}, marks sized by `{title}`"),
        );
    }

    fn chart(&mut self) -> ChartSpec {
        let plan = self.sheet.plan;
        if plan.support == SupportLevel::Unsupported {
            self.block(
                Construct::Sheet,
                "the visual plan does not support this sheet",
            );
        }
        let measure_values = plan
            .table
            .measure_fold
            .as_ref()
            .and_then(|fold| self.measure_values(fold));
        self.measure_values.clone_from(&measure_values);
        self.banding();
        let references = self.references();
        self.check_shelves();
        let rows = self.shelf(&plan.table.rows);
        let columns = self.shelf(&plan.table.columns);

        let used: BTreeSet<u32> = plan
            .table
            .grid
            .cells
            .iter()
            .flat_map(|c| c.layers.iter().copied())
            .collect();
        let mut layers = Vec::new();
        for layer in plan.layers.iter().filter(|l| used.contains(&l.index)) {
            self.check_layout(layer);
            layers.push(self.layer(layer));
        }
        if layers.is_empty() {
            self.block(Construct::Sheet, "no layer draws a pane");
        }

        let mut axes = Vec::new();
        let mut headers = Vec::new();
        // Column headers under a vertical axis sit below the plot, and Tableau labels them above it.
        let labelled_above =
            plan.table.columns.slots.is_empty() && !plan.table.rows.slots.is_empty();
        // The library draws a row header at a stored width only as a band, which it does when a
        // shelf nests headers.
        let banded = plan.table.rows.headers.len() > 1 || plan.table.columns.headers.len() > 1;
        for (shelf, columns) in [(&plan.table.rows, false), (&plan.table.columns, true)] {
            for slot in &shelf.slots {
                for axis in &slot.axes {
                    if let Some(spec) = self.axis(axis) {
                        axes.push(spec);
                    }
                }
            }
            for (level, header) in shelf.headers.iter().enumerate() {
                // Measure Names keeps the members' order.
                let names = plan
                    .table
                    .measure_fold
                    .as_ref()
                    .and_then(|f| f.names.as_ref());
                let is_names = names.is_some_and(|n| n.instance == header.field.instance);
                let (list, sort) = if is_names {
                    (None, None)
                } else {
                    let enclosing: Vec<&NodeId> = shelf.headers[..level]
                        .iter()
                        .map(|h| &h.field.instance)
                        .collect();
                    self.header_order(&header.field, &enclosing)
                };
                let (order, order_last) = list.map_or((None, None), MemberList::split);
                // Tableau writes no field label for Measure Names.
                let label_hidden = shelf.field_labels_hidden || is_names;
                let field_label = (columns && labelled_above && !label_hidden)
                    .then(|| display_name(self.sheet.model, &header.field))
                    .filter(|label| {
                        self.sheet
                            .fields
                            .get(&header.field.instance)
                            .is_some_and(|f| &f.title != label)
                    });
                if !header.visible
                    || order.is_some()
                    || order_last.is_some()
                    || sort.is_some()
                    || field_label.is_some()
                    || label_hidden
                    || header.height.is_some()
                    || (banded && header.width.is_some())
                {
                    headers.push(HeaderSpec {
                        field: self.key(&header.field),
                        hidden: !header.visible,
                        order,
                        order_last,
                        sort,
                        field_label,
                        field_label_hidden: label_hidden,
                        height: header.height,
                        width: header.width.filter(|_| banded),
                    });
                }
            }
        }
        for shelf in [&plan.table.rows, &plan.table.columns] {
            for line in [&shelf.dividers.pane, &shelf.dividers.header] {
                self.check_pattern(line.as_ref(), "a divider");
                self.check_width(line.as_ref(), "a divider");
            }
        }
        ChartSpec {
            title: None,
            rows,
            columns,
            layers,
            axes,
            headers,
            references,
            dividers: dividers(&plan.table.rows, &plan.table.columns),
            measure_values,
            grain: self.sheet.grain.map(|(key, _)| key.to_owned()),
            background: plan.table.background.as_deref().map(background),
            pane_border: (self.theme() == Some("clean")).then(|| CLEAN_PANE_BORDER.to_owned()),
            map: None,
        }
    }

    /// The name of the workbook's style theme (`clean`, `modern`, `custom`); absent: the default.
    fn theme(&self) -> Option<&str> {
        let theme = self.sheet.workbook.style.theme.as_ref();
        theme.and_then(|t| t.name.as_deref())
    }

    /// Measure Values as the chart draws it, from the query's unpivoted rows. Drawn: Measure
    /// Names in headers, splitting marks (detail), coloring, sizing or labelling them, or joining
    /// a line's marks (path); Measure Values on an axis, as the text of a mark, coloring or sizing
    /// it, as a slice's angle, or on detail. Measure Names without Measure Values names each
    /// layer's marks by its axis measure. Anything else blocks the sheet.
    fn measure_values(&mut self, fold: &MeasureFold) -> Option<MeasureValuesSpec> {
        let Some(names) = &fold.names else {
            self.block(
                Construct::MeasureValues,
                "Measure Values without Measure Names in the view",
            );
            return None;
        };
        let values = fold.values.as_ref();
        if fold.measures.is_empty() {
            self.block(
                Construct::MeasureValues,
                if values.is_some() {
                    "Measure Values whose measures the workbook does not list"
                } else {
                    "Measure Names without Measure Values, on layers whose measures are not established"
                },
            );
            return None;
        }
        for layer in &self.sheet.plan.layers {
            // Measure Names on a line's Path joins the members' marks in the fold's order, unless
            // it also colours the line: the line would split into one mark per member.
            let names_path_drawn = layer.mark == MarkType::Line
                && !layer
                    .channels
                    .iter()
                    .any(|b| b.channel == Channel::Color && b.field.instance == names.instance);
            for binding in &layer.channels {
                let allowed = if binding.field.instance == names.instance {
                    matches!(
                        binding.channel,
                        Channel::Detail
                            | Channel::Tooltip
                            | Channel::Color
                            | Channel::Label
                            | Channel::Size
                    ) || (binding.channel == Channel::Path && names_path_drawn)
                } else if values.is_some_and(|v| binding.field.instance == v.instance) {
                    // On Detail, Measure Values is a measure: aggregated, it splits no mark.
                    matches!(
                        binding.channel,
                        Channel::Label
                            | Channel::Tooltip
                            | Channel::Color
                            | Channel::Angle
                            | Channel::Detail
                            | Channel::Size
                    )
                } else {
                    true
                };
                if !allowed {
                    let what = if binding.field.instance == names.instance {
                        "Measure Names"
                    } else {
                        "Measure Values"
                    };
                    self.block(
                        Construct::MeasureValues,
                        format!("{what} on {}", binding.channel.as_str()),
                    );
                }
            }
        }
        let saved = |measure: &FieldUse| MeasureMemberSpec {
            key: tableau_id(self.sheet.model, measure),
            instance: measure.instance.clone(),
            title: self.member_title(measure),
            tableau_format: fold
                .formats
                .iter()
                .find(|f| f.instance == measure.instance)
                .map(|f| f.format.clone()),
        };
        let mut members: Vec<MeasureMemberSpec> = if let Some(wired) = self.sheet.measure_members {
            if let Some(missing) = fold
                .measures
                .iter()
                .find(|measure| !wired.iter().any(|m| m.instance == measure.instance))
            {
                self.block(
                    Construct::MeasureValues,
                    format!(
                        "the wired query does not list saved member `{}`",
                        tableau_id(self.sheet.model, missing)
                    ),
                );
                return None;
            }
            let mut members = Vec::with_capacity(wired.len());
            for member in wired {
                let spec = if let Some(measure) =
                    fold.measures.iter().find(|m| m.instance == member.instance)
                {
                    saved(measure)
                } else if let Some(spec) = self.extra_measure_member(member) {
                    spec
                } else {
                    self.block(
                        Construct::MeasureValues,
                        format!("wired member `{}` has no model field", member.name),
                    );
                    return None;
                };
                members.push(spec);
            }
            members
        } else {
            fold.measures.iter().map(&saved).collect()
        };
        // Beside Measure Values, a layer on an axis of its own measure names its marks by that
        // measure: Tableau's rows carry it as a member of Measure Names with no value.
        let plan = self.sheet.plan;
        for other in plan.layers.iter().filter_map(|l| axis_field(plan, l)) {
            if values.is_some_and(|v| other.instance != v.instance)
                && !members.iter().any(|m| m.instance == other.instance)
            {
                members.push(saved(other));
            }
        }
        let mut titles = BTreeSet::new();
        for member in &members {
            if !titles.insert(&member.title) {
                self.block(
                    Construct::MeasureValues,
                    format!("two measures named `{}`", member.title),
                );
            }
        }
        Some(MeasureValuesSpec {
            names: self.key(names),
            values: values.map(|v| self.key(v)),
            members,
        })
    }

    fn extra_measure_member(&self, member: &MeasureValuesMember) -> Option<MeasureMemberSpec> {
        let model = self.sheet.model;
        let instance = model.instance(&member.instance)?;
        let field = model.field(instance.field.as_ref()?)?;
        let measure = FieldUse {
            instance: instance.id.clone(),
            field: field.id.clone(),
            continuous: instance.continuous.unwrap_or(true),
            role: instance.role,
        };
        let workbook = self.sheet.workbook;
        let tableau_format = workbook
            .worksheets
            .iter()
            .find(|ws| ws.id == self.sheet.plan.id)
            .and_then(|ws| {
                let reference = FieldRef::new(Some(&instance.datasource), &instance.name);
                rfm_visual::measure_member_format(workbook, ws, &reference, Some(field))
            });
        Some(MeasureMemberSpec {
            key: member.name.clone(),
            instance: member.instance.clone(),
            title: self.member_title(&measure),
            tableau_format,
        })
    }

    /// The name Tableau gives a member of Measure Names: the alias the workbook sets for it,
    /// else the measure's name, with its aggregation when not the field's default.
    fn member_title(&self, measure: &FieldUse) -> String {
        measure_alias(self.sheet.model, self.sheet.workbook, measure)
            .unwrap_or_else(|| member_name(self.sheet.model, measure))
    }

    /// The font the sheet's tooltip text starts from where it leaves it unset
    /// ([`crate::zones::tooltip_font`]).
    fn tooltip_font(&self) -> (Option<String>, Option<f64>, Option<String>) {
        let sheet = self
            .sheet
            .workbook
            .worksheets
            .iter()
            .find(|w| w.id == self.sheet.plan.id)
            .map_or(&[][..], |w| w.style.as_slice());
        let theme = self.sheet.workbook.style.theme.as_ref();
        crate::zones::tooltip_font(
            &self.sheet.workbook.style.rules,
            sheet,
            theme.and_then(|t| t.name.as_deref()),
        )
    }

    /// Banding is not drawn: a band color the worksheet sets is a setting ignored.
    fn banding(&mut self) {
        let Some(worksheet) = self
            .sheet
            .workbook
            .worksheets
            .iter()
            .find(|w| w.id == self.sheet.plan.id)
        else {
            return;
        };
        let banded = worksheet
            .style
            .iter()
            .flat_map(|rule| &rule.formats)
            .filter(|f| f.attr == "band-color")
            .filter_map(|f| f.value.as_deref())
            .any(|color| !(color.len() == 9 && color.ends_with("00")));
        if banded {
            self.note(
                Diagnostic::info(
                    codes::BANDING,
                    format!(
                        "the row or column banding of `{}` is not drawn",
                        self.sheet.plan.name
                    ),
                )
                .with_support(SupportLevel::Approximate),
            );
        }
    }

    /// The reference lines and bands; each the chart cannot draw as Tableau does blocks the sheet,
    /// or is left out of it by [`lower`].
    /// Two lines paired in the workbook are one band, the first in document order its `from`.
    fn references(&mut self) -> Vec<ReferenceSpec> {
        let lines = &self.sheet.plan.reference_lines;
        let mut out = Vec::new();
        let mut edges = BTreeSet::new();
        for (index, line) in lines.iter().enumerate() {
            if edges.contains(&line.id) {
                continue;
            }
            let spec = match &line.band_with {
                None => self.reference_line(index, line),
                Some(other) => match lines.iter().find(|l| &l.id == other && l.id != line.id) {
                    Some(to) => {
                        edges.insert(to.id.clone());
                        self.reference_band(index, line, to)
                    }
                    None => {
                        self.block(
                            Construct::ReferenceLine,
                            format!("reference band {index}, whose other edge is not planned"),
                        );
                        None
                    }
                },
            };
            out.extend(spec);
        }
        out
    }

    fn reference_line(&mut self, index: usize, line: &ReferenceLinePlan) -> Option<ReferenceSpec> {
        let what = format!("reference line {index}");
        let noted = self.out.diagnostics.len();
        let axis = self.reference_axis(&what, line);
        let value = self.reference_value(&what, &line.value);
        let mut stroke = self.stroke(&what, &line.style);
        if line.style.line_visible == Some(false) {
            // Not drawn, yet the axis still spans it.
            stroke.opacity = Some(0.0);
        }
        let filled = self.reference_fills(&what, &line.style);
        self.reference_label(&what, line);
        self.reference_tooltip(&what, [line]);
        // With its axis there, the last blocker is the one of its value.
        if axis.is_some() && value.is_none() && !filled && self.can_be_left_out(line) {
            self.out.omissions.extend(self.out.blockers.last().cloned());
            self.line_notes
                .extend_from_slice(&self.out.diagnostics[noted..]);
        }
        Some(ReferenceSpec::Line {
            axis: axis?,
            scope: line.scope,
            value: value?,
            line: stroke,
            plan: line.id.clone(),
        })
    }

    /// Whether the chart can be drawn without a line it cannot place: one at a total, or at a date
    /// on a date axis.
    fn can_be_left_out(&self, line: &ReferenceLinePlan) -> bool {
        // With no stroke and no label Tableau shows only its scale, which the marks would lose.
        if line.style.line_visible == Some(false) && line.label.as_deref() == Some("none") {
            return false;
        }
        match &line.value {
            ReferenceValue::Aggregate { function, .. } => *function == ReferenceAggregate::Total,
            ReferenceValue::Constant { value } => {
                let axis = line.axis.as_ref().map(|axis| self.value_type(axis));
                let date = value
                    .trim()
                    .strip_prefix('#')
                    .and_then(|date| date.strip_suffix('#'))
                    .map(str::trim);
                axis == Some(QueryFieldType::Date)
                    && date.is_some_and(|date| {
                        parse_date(date).is_some() || parse_date_time(date).is_some()
                    })
            }
            ReferenceValue::Parameter { .. } => false,
        }
    }

    fn reference_band(
        &mut self,
        index: usize,
        from: &ReferenceLinePlan,
        to: &ReferenceLinePlan,
    ) -> Option<ReferenceSpec> {
        let what = format!("reference band {index}");
        let axis = self.reference_axis(&what, from);
        if from.axis.as_ref().map(|f| &f.instance) != to.axis.as_ref().map(|f| &f.instance) {
            self.block(
                Construct::ReferenceLine,
                format!("{what}, whose edges are on different axes"),
            );
        }
        if from.scope != to.scope {
            self.block(
                Construct::ReferenceLine,
                format!("{what}, whose edges have different scopes"),
            );
        }
        let low = self.reference_value(&what, &from.value);
        let high = self.reference_value(&what, &to.value);
        let style = if from.band_style.is_empty() {
            &to.band_style
        } else {
            &from.band_style
        };
        if style.is_empty() {
            self.deviation(format!(
                "{what} has no format in the workbook: Tableau's default band is not known, the library's fill applies and no edges are drawn"
            ));
        }
        if !from.band_style.is_empty()
            && !to.band_style.is_empty()
            && from.band_style != to.band_style
        {
            self.deviation(format!(
                "{what} has a format for each edge: the first edge's applies"
            ));
        }
        for edge in [from, to] {
            if !edge.style.is_empty() {
                self.deviation(format!(
                    "the line format of an edge of {what} is not drawn: the band's format applies"
                ));
            }
            self.reference_label(&what, edge);
        }
        self.reference_tooltip(&what, [from, to]);
        let (fill, fill_opacity) = match style.fill.as_deref() {
            Some(written) => match split_color(written) {
                Some((color, opacity)) => (Some(color), Some(opacity.unwrap_or(1.0))),
                None => {
                    self.deviation(format!(
                        "the fill `{written}` of {what} is not a color: the library's applies"
                    ));
                    (None, None)
                }
            },
            None => (None, None),
        };
        let strokes =
            style.stroke_color.is_some() || style.stroke_size.is_some() || style.pattern.is_some();
        let edges =
            (strokes && style.line_visible != Some(false)).then(|| self.stroke(&what, style));
        self.reference_fills(&what, style);
        Some(ReferenceSpec::Band {
            axis: axis?,
            scope: from.scope,
            from: low?,
            to: high?,
            fill,
            fill_opacity,
            edges,
            plan: [from.id.clone(), to.id.clone()],
        })
    }

    /// The query field of the axis a reference is drawn across: one of the chart's axes.
    fn reference_axis(&mut self, what: &str, line: &ReferenceLinePlan) -> Option<String> {
        let Some(axis) = &line.axis else {
            self.block(
                Construct::ReferenceLine,
                format!("{what}, whose axis the workbook does not name"),
            );
            return None;
        };
        let table = &self.sheet.plan.table;
        let drawn = [&table.rows, &table.columns]
            .into_iter()
            .flat_map(|s| &s.slots)
            .flat_map(|s| &s.axes)
            .any(|a| a.field.instance == axis.instance);
        if !drawn {
            let title = self.title(axis);
            self.block(
                Construct::ReferenceLine,
                format!("{what} on `{title}`, which has no axis"),
            );
            return None;
        }
        Some(self.key(axis))
    }

    /// A reference value the chart computes as Tableau does; anything else blocks the sheet.
    fn reference_value(
        &mut self,
        what: &str,
        value: &ReferenceValue,
    ) -> Option<ReferenceValueSpec> {
        match value {
            ReferenceValue::Constant { value } => match value.trim().parse::<f64>() {
                Ok(v) if v.is_finite() => Some(ReferenceValueSpec::Constant { value: v }),
                _ => {
                    self.block(
                        Construct::ReferenceLine,
                        format!("{what} at `{value}`, which is not a number"),
                    );
                    None
                }
            },
            ReferenceValue::Parameter { field } => {
                if let Some(spec) = self.parameter_reference(what, field) {
                    return spec;
                }
                let title = self.title(field);
                self.block(
                    Construct::ReferenceLine,
                    format!("{what} at the value of parameter `{title}`, which is no parameter"),
                );
                None
            }
            ReferenceValue::Aggregate { function, field } => {
                // A parameter is one value, which its average, least, greatest and median are.
                if matches!(
                    function,
                    ReferenceAggregate::Average
                        | ReferenceAggregate::Min
                        | ReferenceAggregate::Max
                        | ReferenceAggregate::Median
                ) && let Some(spec) = self.parameter_reference(what, field)
                {
                    return spec;
                }
                let function = match function {
                    ReferenceAggregate::Average => ReferenceFunction::Average,
                    ReferenceAggregate::Min => ReferenceFunction::Minimum,
                    ReferenceAggregate::Max => ReferenceFunction::Maximum,
                    ReferenceAggregate::Sum => ReferenceFunction::Sum,
                    ReferenceAggregate::Median => ReferenceFunction::Median,
                    ReferenceAggregate::Total => {
                        self.block(
                            Construct::ReferenceLine,
                            format!("{what} at a total, which only the query can compute"),
                        );
                        return None;
                    }
                };
                if self.sheet.fields.get(&field.instance).is_none() {
                    let title = self.title(field);
                    self.block(
                        Construct::ReferenceLine,
                        format!("{what} over `{title}`, which the query does not return"),
                    );
                    return None;
                }
                Some(ReferenceValueSpec::Aggregate {
                    function,
                    field: self.key(field),
                })
            }
        }
    }

    /// The value of a reference at a parameter, `None` when `field` is no parameter: the app
    /// input the line follows when the parameter is one and is a number or a date, else a
    /// blocked sheet (`Some(None)`).
    fn parameter_reference(
        &mut self,
        what: &str,
        field: &FieldUse,
    ) -> Option<Option<ReferenceValueSpec>> {
        let input = rfm_plan::parameter_input(self.sheet.model, &field.field)?;
        let title = self.title(field);
        let rfm_ir::plan::PlanInput::Parameter { value_type, .. } = input else {
            return None;
        };
        use rfm_ir::plan::ScalarType;
        if !matches!(
            value_type,
            ScalarType::Integer | ScalarType::Real | ScalarType::Date | ScalarType::DateTime
        ) {
            self.block(
                Construct::ReferenceLine,
                format!("{what} at the value of parameter `{title}`, which is no number or date"),
            );
            return Some(None);
        }
        let Some(input) = self.sheet.parameters.get(&field.field) else {
            self.block(
                Construct::ReferenceLine,
                format!("{what} at the value of parameter `{title}`, which is no app input"),
            );
            return Some(None);
        };
        Some(Some(ReferenceValueSpec::Parameter {
            input: input.key.clone(),
        }))
    }

    /// The stroke a reference line's format sets; what it leaves unset is the library's, noted.
    fn stroke(&mut self, what: &str, style: &ReferenceStyle) -> LineStyleSpec {
        let mut spec = LineStyleSpec::default();
        let mut unset = Vec::new();
        match style.stroke_color.as_deref().map(|c| (c, split_color(c))) {
            Some((_, Some((color, opacity)))) => {
                spec.color = Some(color);
                spec.opacity = opacity;
            }
            Some((written, None)) => self.deviation(format!(
                "the line color `{written}` of {what} is not a color: the library's applies"
            )),
            None => unset.push("color"),
        }
        match style.stroke_size.as_deref().map(|s| (s, s.trim().parse::<f64>())) {
            Some((_, Ok(width))) if width.is_finite() && width > 0.0 => spec.width = Some(width),
            Some((written, _)) => self.deviation(format!(
                "the line width `{written}` of {what} is not a positive number: the library's applies"
            )),
            None => unset.push("width"),
        }
        match style.pattern.as_deref().map(|p| (p, line_pattern(p))) {
            Some((_, Some(pattern))) => spec.pattern = Some(pattern),
            Some((written, None)) => self.deviation(format!(
                "the line pattern `{written}` of {what} is not one the library draws: solid"
            )),
            None => unset.push("pattern"),
        }
        if spec.pattern.is_some_and(|p| p != LinePattern::Solid)
            && spec.width.is_some_and(|w| w != 1.0)
        {
            self.deviation(format!(
                "the dash lengths of {what} are Tableau's at 1 px, not scaled to its width"
            ));
        }
        if spec.pattern == Some(LinePattern::Solid) {
            spec.pattern = None;
        }
        if !unset.is_empty() {
            self.deviation(format!(
                "the workbook sets no line {} for {what}: the library's applies",
                unset.join(", ")
            ));
        }
        spec
    }

    /// Fills above and below a line, which the library does not draw: whether one is visible.
    fn reference_fills(&mut self, what: &str, style: &ReferenceStyle) -> bool {
        let mut filled = false;
        for (side, fill) in [("above", &style.fill_above), ("below", &style.fill_below)] {
            let transparent = fill
                .as_deref()
                .is_none_or(|c| split_color(c).is_some_and(|(_, o)| o == Some(0.0)));
            if !transparent {
                filled = true;
                self.deviation(format!("the fill {side} {what} is not drawn"));
            }
        }
        filled
    }

    /// A reference's label, which the chart does not draw.
    fn reference_label(&mut self, what: &str, line: &ReferenceLinePlan) {
        if line.label.as_deref() != Some("none") {
            let label = line.label.as_deref().unwrap_or("default");
            self.deviation(format!("the {label} label of {what} is not drawn"));
        }
    }

    /// A reference's tooltip, which the chart does not show; none to show unless one of its lines
    /// has one.
    fn reference_tooltip<const N: usize>(&mut self, what: &str, lines: [&ReferenceLinePlan; N]) {
        if lines
            .iter()
            .all(|l| l.tooltip_type.as_deref() == Some("none"))
        {
            return;
        }
        self.note(
            Diagnostic::warning(
                codes::PLAN_SETTING,
                format!("{what} has no tooltip in the app"),
            )
            .with_support(SupportLevel::Approximate),
        );
    }

    fn deviation(&mut self, message: String) {
        self.note(
            Diagnostic::warning(codes::REFERENCE_STYLE, message)
                .with_support(SupportLevel::Approximate),
        );
    }

    /// Notes a line pattern the library does not draw (the line is drawn solid).
    fn check_pattern(&mut self, line: Option<&LineFormat>, what: &str) {
        if let Some(LineFormat::Drawn {
            pattern: Some(written),
            ..
        }) = line
            && line_pattern(written).is_none()
        {
            self.note(
                Diagnostic::warning(
                    codes::PLAN_SETTING,
                    format!(
                        "the line pattern `{written}` of {what} is not one the library draws: solid"
                    ),
                )
                .with_support(SupportLevel::Approximate),
            );
        }
    }

    /// Notes a line width the library does not draw (the line is drawn 1 px wide).
    fn check_width(&mut self, line: Option<&LineFormat>, what: &str) {
        if let Some(LineFormat::Drawn {
            width: Some(width), ..
        }) = line
        {
            self.note(
                Diagnostic::warning(
                    codes::PLAN_SETTING,
                    format!("the width {width} px of {what} is not carried: 1 px"),
                )
                .with_support(SupportLevel::Approximate),
            );
        }
    }

    /// The shelf arrangements the grammar rejects.
    fn check_shelves(&mut self) {
        let table = &self.sheet.plan.table;
        let (rows, columns) = (&table.rows, &table.columns);
        if rows.slots.len() > 1 && columns.slots.len() > 1 {
            self.block(
                Construct::Shelves,
                "several continuous fields on both rows and columns",
            );
        }
        for (shelf, name) in [(rows, "rows"), (columns, "columns")] {
            if shelf.slots.len() > 1 && !shelf.headers.is_empty() {
                self.block(
                    Construct::Shelves,
                    format!("discrete headers with several continuous fields on {name}"),
                );
            }
            if shelf.slots.iter().any(|s| s.axes.len() > 2) {
                self.block(
                    Construct::Shelves,
                    format!("more than two axes in one pane on {name}"),
                );
            }
        }
        let dual = |s: &ShelfPlan| s.slots.iter().any(|slot| slot.axes.len() > 1);
        if dual(rows) && dual(columns) {
            self.block(Construct::Shelves, "a dual axis on both rows and columns");
        }
    }

    fn shelf(&mut self, shelf: &ShelfPlan) -> Vec<ShelfItem> {
        let mut items = Vec::new();
        for header in &shelf.headers {
            if header.field.continuous {
                let title = self.title(&header.field);
                self.block(
                    Construct::Shelves,
                    format!("continuous field `{title}` drawn as headers"),
                );
            }
            items.push(ShelfItem::Discrete {
                field: self.key(&header.field),
            });
        }
        for slot in &shelf.slots {
            for axis in &slot.axes {
                if !axis.field.continuous {
                    let title = self.title(&axis.field);
                    self.block(
                        Construct::Shelves,
                        format!("discrete field `{title}` drawn as an axis"),
                    );
                }
                self.use_spec(&axis.field);
            }
            match slot.axes.as_slice() {
                [axis] => items.push(ShelfItem::Continuous {
                    field: self.key(&axis.field),
                }),
                [primary, secondary, ..] => {
                    if slot.dual.as_ref().is_some_and(|d| d.primary_on_top) {
                        let title = self.title(&primary.field);
                        self.note(
                            Diagnostic::warning(
                                codes::PLAN_SETTING,
                                format!("the marks of `{title}` are drawn under the second axis's, not above them"),
                            )
                            .with_support(SupportLevel::Approximate),
                        );
                    }
                    items.push(ShelfItem::DualAxis {
                        primary: self.key(&primary.field),
                        secondary: self.key(&secondary.field),
                        synchronized: slot.dual.as_ref().is_some_and(|d| d.synchronized),
                    });
                }
                // A slot without an axis draws nothing.
                [] => {}
            }
        }
        items
    }

    fn layer(&mut self, layer: &Layer) -> LayerSpec {
        let mark = match layer.mark {
            MarkType::FilledMap | MarkType::Density => {
                self.block(Construct::Mark, format!("{} marks", layer.mark.as_str()));
                layer.mark.as_str()
            }
            other => other.as_str(),
        };
        let mut spec = LayerSpec {
            plan_layer: layer.index,
            mark: mark.to_owned(),
            measure: axis_field(self.sheet.plan, layer).map(|f| self.key(f)),
            color: None,
            size: None,
            shape: None,
            label: Vec::new(),
            labels_hidden: false,
            label_text: None,
            label_color: None,
            label_font_size: None,
            label_font_family: None,
            label_bold: None,
            label_marks: None,
            label_side: None,
            tooltip: Vec::new(),
            tooltip_text: None,
            detail: Vec::new(),
            path: None,
            angle: None,
            stack: None,
            opacity: None,
            blank_shape: self.blank_shape(layer),
            grain: None,
            line_width: None,
            band: None,
            pie_diameter: None,
            markers: false,
            border: None,
        };
        if let Some((_, query)) = self.sheet.grain {
            // The plan numbers panes by document position, the marks card for all panes 0.
            let pane = self
                .sheet
                .workbook
                .worksheets
                .iter()
                .find(|w| w.id == self.sheet.plan.id)
                .and_then(|w| w.panes.iter().position(|p| p.id == layer.pane));
            spec.grain = pane.and_then(|k| query.grain_of(k));
            if spec.grain.is_none() {
                self.block(
                    Construct::Sheet,
                    format!(
                        "layer {} draws a pane at no grain of the query",
                        layer.index
                    ),
                );
            }
        }
        let tooltip_shown = layer.tooltip.as_ref().is_none_or(|t| t.shown);
        let mut single = BTreeSet::new();
        for binding in &layer.channels {
            let field = &binding.field;
            let one_field = matches!(
                binding.channel,
                Channel::Size | Channel::Shape | Channel::Path | Channel::Angle
            );
            if one_field && !single.insert(binding.channel) {
                self.block(
                    Construct::Channel,
                    format!(
                        "a second field `{}` on {}",
                        self.title(field),
                        binding.channel.as_str()
                    ),
                );
            }
            match binding.channel {
                // Read by `color`, which sees every color binding at once.
                Channel::Color => {}
                Channel::Size => {
                    let gantt_length = layer.mark == MarkType::Gantt && field.continuous;
                    if field.continuous && !gantt_length {
                        self.note(
                            Diagnostic::warning(
                                codes::SIZE_RANGE,
                                format!(
                                    "the sizes of `{}` on layer {} run over the library's range for {} marks: Tableau's range, which its size slider sets, is not in the workbook",
                                    self.title(field),
                                    layer.index,
                                    layer.mark.as_str()
                                ),
                            )
                            .with_support(SupportLevel::Approximate),
                        );
                    }
                    self.mark_field(LegendChannel::Size, field);
                    spec.size = Some(self.use_spec(field));
                }
                Channel::Shape => {
                    if layer.mark != MarkType::Shape {
                        self.block(
                            Construct::Channel,
                            format!("shape on a {} mark", layer.mark.as_str()),
                        );
                    }
                    self.mark_field(LegendChannel::Shape, field);
                    spec.shape = Some(self.use_spec(field));
                }
                Channel::Label => {
                    let use_spec = self.use_spec(field);
                    spec.label.push(use_spec);
                }
                Channel::Tooltip => {
                    if tooltip_shown {
                        let use_spec = self.use_spec(field);
                        spec.tooltip.push(use_spec);
                    }
                }
                Channel::Detail => {
                    let use_spec = self.use_spec(field);
                    spec.detail.push(use_spec);
                }
                Channel::Path => {
                    if layer.mark != MarkType::Line {
                        self.block(
                            Construct::Channel,
                            format!("path on a {} mark", layer.mark.as_str()),
                        );
                    }
                    spec.path = Some(self.use_spec(field));
                }
                Channel::Angle => {
                    if layer.mark != MarkType::Pie || !field.continuous {
                        self.block(
                            Construct::Channel,
                            format!(
                                "angle by `{}` on a {} mark",
                                self.title(field),
                                layer.mark.as_str()
                            ),
                        );
                    }
                    spec.angle = Some(self.use_spec(field));
                }
                Channel::Geometry => {
                    self.block(Construct::Mark, "geometry (map) encoding");
                }
            }
        }
        spec.color = self.color(layer);
        self.mark_settings(layer, &mut spec);
        if tooltip_shown {
            spec.tooltip_text = self.tooltip_text(layer);
        }
        spec.labels_hidden =
            !layer.label.shown && layer.mark != MarkType::Text && !spec.label.is_empty();
        if layer.label.shown || layer.mark == MarkType::Text {
            let font = self.label_font(layer);
            spec.label_text = self.label_text(layer, &spec.label, &font);
            spec.label_color = label_color(&layer.label, spec.label_text.as_deref());
            spec.label_font_size = font.font_size;
            spec.label_font_family = font.font_family;
            spec.label_bold = font.bold.filter(|bold| *bold);
        }
        if layer.label.shown && layer.mark != MarkType::Text {
            spec.label_marks = layer
                .label
                .marks
                .as_ref()
                .and_then(|m| self.label_marks(layer, m));
            spec.label_side = layer.label.side.filter(|_| !self.sheet.map);
        }
        if layer.mark == MarkType::Text && spec.label.is_empty() && spec.label_text.is_none() {
            // Tableau writes "Abc" in every cell of a text table with nothing on Text.
            // A text of its own that the app cannot show is empty, not absent: the kit needs a text.
            spec.label_text = Some(match layer.label.template {
                None => vec![MarkTextPart::text("Abc")],
                Some(_) => Vec::new(),
            });
        }
        let stacks_by_default =
            matches!(layer.mark, MarkType::Bar | MarkType::Area | MarkType::Pie);
        // Stacking matters only where a discrete field splits a position into several marks.
        let splits = layer.channels.iter().any(|c| !c.field.continuous);
        if layer.mark != MarkType::Pie && layer.stacking.stacked != stacks_by_default && splits {
            spec.stack = Some(if layer.stacking.stacked {
                StackSpec::On
            } else {
                StackSpec::Off
            });
        }
        spec.opacity = layer
            .color
            .as_ref()
            .and_then(|c| c.opacity.as_deref())
            .and_then(|o| self.opacity(layer, o));
        spec
    }

    /// The marks a layer's labels are drawn on; `None` for every mark, which is what the app draws
    /// when the field whose range is labelled is not queried.
    fn label_marks(&mut self, layer: &Layer, marks: &LabelMarks) -> Option<LabelMarksSpec> {
        Some(match marks {
            LabelMarks::LineEnds { first, last } => LabelMarksSpec::LineEnds {
                first: *first,
                last: *last,
            },
            LabelMarks::Range {
                min,
                max,
                scope,
                field,
            } => {
                let field = match field {
                    Some(field) if self.sheet.fields.key(&field.instance).is_none() => {
                        let title = self.title(field);
                        self.deviation(format!(
                            "layer {} labels every mark, not the range of `{title}`, which is not queried",
                            layer.index
                        ));
                        return None;
                    }
                    Some(field) => Some(self.use_spec(field)),
                    None => None,
                };
                LabelMarksSpec::Range {
                    min: *min,
                    max: *max,
                    scope: *scope,
                    field,
                }
            }
        })
    }

    /// Opacity as a fraction, from Tableau's 0 to 255; `None` for opaque marks, the default.
    fn opacity(&mut self, layer: &Layer, written: &str) -> Option<f64> {
        match written.trim().parse::<f64>() {
            Ok(o) if (0.0..=255.0).contains(&o) => {
                (o < 255.0).then(|| (o / 255.0 * 100.0).round() / 100.0)
            }
            _ => {
                self.note(
                    Diagnostic::warning(
                        codes::PLAN_SETTING,
                        format!(
                            "the opacity `{written}` of layer {} is not between 0 and 255: marks are opaque",
                            layer.index
                        ),
                    )
                    .with_support(SupportLevel::Approximate),
                );
                None
            }
        }
    }

    /// Whether Tableau sizes a circle of one size by its band: where every layer draws circles and
    /// a shelf is discrete with no continuous field on the other, or neither shelf holds a
    /// continuous field. Not in a scatter (continuous fields on both shelves, or on one with the
    /// other empty), whose diameter follows the mark size by a rule not yet measured, nor beside
    /// other marks (circles drawn with Gantt bars and text keep a small size at a large one).
    fn circles_banded(&self) -> bool {
        if self
            .sheet
            .plan
            .layers
            .iter()
            .any(|l| l.mark != MarkType::Circle)
        {
            return false;
        }
        let table = &self.sheet.plan.table;
        match (shelf_kind(&table.rows), shelf_kind(&table.columns)) {
            (ShelfHolds::Continuous, other) | (other, ShelfHolds::Continuous) => {
                other == ShelfHolds::Discrete
            }
            _ => true,
        }
    }

    /// Whether the library sizes a pie by its band: a shelf is discrete with no continuous field
    /// on the other, so each pie has a cell of a header's members (`circles_banded`'s rule, less
    /// the single pane).
    fn pies_banded(&self) -> bool {
        let table = &self.sheet.plan.table;
        match (shelf_kind(&table.rows), shelf_kind(&table.columns)) {
            (ShelfHolds::Continuous, other) | (other, ShelfHolds::Continuous) => {
                other == ShelfHolds::Discrete
            }
            (ShelfHolds::Empty, ShelfHolds::Empty) => false,
            _ => true,
        }
    }

    /// Whether a chart's marks card draws every mark with one image of the workbook that has no
    /// visible pixel (a common way to show only a label, or to give an action a place to click).
    /// By the name the workbook holds it under, `:custom/` names too.
    fn blank_shape(&self, layer: &Layer) -> bool {
        !self.sheet.map
            && layer.mark == MarkType::Shape
            && layer
                .shape
                .as_ref()
                .filter(|s| s.field.is_none())
                .and_then(|s| s.default.as_ref())
                .is_some_and(|name| {
                    let facts = &self.sheet.workbook.shape_facts;
                    facts
                        .iter()
                        .any(|f| f.name == *name && f.blank == Some(true))
                })
    }

    /// The marks-card settings: Tableau's mark size as a line's width, a bar's share of its band,
    /// a pie's or a circle's diameter, line markers; the settings the grammar has no place for,
    /// each as a diagnostic.
    fn mark_settings(&mut self, layer: &Layer, spec: &mut LayerSpec) {
        let index = layer.index;
        let mut settings = Vec::new();
        if let Some(shape) = &layer.shape {
            if let Some(default) = shape.default.as_ref().filter(|_| !spec.blank_shape) {
                settings.push(format!("the shape `{default}`"));
            }
            if !shape.assignments.is_empty() {
                settings.push(format!(
                    "{} explicit shape assignments",
                    shape.assignments.len()
                ));
            }
        }
        let sized = layer.size.as_ref().and_then(|s| s.field.as_ref()).is_some();
        let fixed = layer
            .size
            .as_ref()
            .and_then(|s| s.default.as_deref())
            .and_then(|d| d.parse::<f64>().ok())
            .filter(|d| d.is_finite() && *d > 0.0);
        // Across a continuous field the library draws a tick of its own length.
        let own = layer.mark == MarkType::Gantt
            && shelf_kind(&self.sheet.plan.table.rows) == ShelfHolds::Continuous
            && shelf_kind(&self.sheet.plan.table.columns) == ShelfHolds::Continuous;
        match (layer.mark, fixed) {
            (MarkType::Line, Some(size)) if !sized => spec.line_width = Some(line_width(size)),
            (MarkType::Bar | MarkType::Gantt, s) if !sized && !own => spec.band = Some(bar_band(s)),
            (MarkType::Pie, Some(size)) if !sized => spec.pie_diameter = Some(pie_diameter(size)),
            // The largest pie's diameter: the others are sized by area below it.
            (MarkType::Pie, Some(size))
                if self.pies_banded()
                    && layer
                        .size
                        .as_ref()
                        .and_then(|s| s.field.as_ref())
                        .is_some_and(|f| f.continuous) =>
            {
                spec.band = Some(pie_diameter(size));
            }
            (MarkType::Circle, size) if !sized && self.circles_banded() => {
                spec.band = Some(circle_band(size));
            }
            _ => {
                if let Some(default) = layer.size.as_ref().and_then(|s| s.default.as_ref()) {
                    settings.push(format!("the mark size `{default}`"));
                }
            }
        }
        if layer.size.as_ref().is_some_and(|s| s.scale.is_some()) {
            settings.push("the size range".to_owned());
        }
        spec.markers = layer.mark == MarkType::Line && layer.markers.as_deref() == Some("all");
        // Tableau draws no border round text, lines or shapes, whatever the pane writes.
        if !matches!(
            layer.mark,
            MarkType::Text | MarkType::Line | MarkType::Shape
        ) {
            spec.border = layer
                .border
                .as_ref()
                .map(|c| c.to_ascii_lowercase())
                .filter(|c| is_hex_color(c));
        }
        for setting in settings {
            self.note(
                Diagnostic::warning(
                    codes::PLAN_SETTING,
                    format!("{setting} of layer {index} is not carried: the library's applies"),
                )
                .with_support(SupportLevel::Approximate),
            );
        }
    }

    /// The tooltip text as the workbook writes it, when every part has a place in the app: literal
    /// text and the fields of the sheet's query. Otherwise the library's text (one line per field
    /// on Tooltip) with a diagnostic naming what is missing; with no field on Tooltip, that text
    /// would be no tooltip at all, so the template is written without what is missing. Tableau's
    /// default tooltip is written out as text in its own styles.
    fn tooltip_text(&mut self, layer: &Layer) -> Option<Vec<MarkTextPart>> {
        let index = layer.index;
        let Some(template) = layer.tooltip.as_ref().and_then(|t| t.template.as_ref()) else {
            return self.default_tooltip(layer);
        };
        let listed = layer.channels.iter().any(|b| b.channel == Channel::Tooltip);
        // `<All Fields>` is Tableau's default tooltip, written where the placeholder stands (one in
        // a worksheet's markup is that worksheet's filter, not text).
        let all_fields = without_tooltip_sheets(&template.parts)
            .0
            .iter()
            .any(|p| matches!(p, TemplatePart::Placeholder { name, .. } if name == ALL_FIELDS))
            .then(|| self.default_tooltip(layer))
            .flatten();
        let fallback = if listed {
            "the app's tooltip lists the fields on Tooltip"
        } else {
            "the app's tooltip is the rest of the text"
        };
        let other_axis = self.other_axis_measures(layer);
        self.mark_text(
            index,
            "tooltip",
            fallback,
            template,
            TextContext {
                formats: &layer.value_formats,
                reduce: !listed,
                all_fields: all_fields.as_deref(),
                other_axis: &other_axis,
                label_font: None,
            },
        )
    }

    /// The measures of the other axes of a layer's dual axis that the layer's marks card does not
    /// hold, when Measure Names is on the card. Such a layer's marks are each one measure's, as
    /// Measure Values' are: Tableau's tooltip on one leaves out the whole line of the other axis's
    /// measure (seen on five views of two workbooks: the hovered mark holds no value for it). A
    /// measure on the card keeps its line, and so do both axes' measures on a layer without
    /// Measure Names (seen on two views, one of them a running sum whose marks carried the other
    /// axis's measure).
    fn other_axis_measures(&self, layer: &Layer) -> Vec<FieldUse> {
        let Some(own) = layer.axis.as_ref() else {
            return Vec::new();
        };
        let model = self.sheet.model;
        let by_names = layer.channels.iter().any(|b| {
            matches!(
                model.field(&b.field.field).map(|f| f.kind),
                Some(FieldKind::MeasureNames)
            )
        });
        if !by_names {
            return Vec::new();
        }
        let table = &self.sheet.plan.table;
        let shelf = match own.shelf {
            ShelfKind::Rows => &table.rows,
            ShelfKind::Columns => &table.columns,
        };
        let Some(slot) = shelf.slots.iter().find(|s| s.index == own.slot) else {
            return Vec::new();
        };
        let own_index = usize::try_from(own.axis).ok();
        let own_field = own_index.and_then(|k| slot.axes.get(k)).map(|a| &a.field);
        if own_field.is_none() {
            return Vec::new();
        }
        slot.axes
            .iter()
            .enumerate()
            .filter(|(k, _)| Some(*k) != own_index)
            .map(|(_, a)| &a.field)
            .filter(|f| own_field.is_none_or(|o| o.instance != f.instance))
            .filter(|f| {
                !layer
                    .channels
                    .iter()
                    .any(|b| b.field.instance == f.instance)
            })
            .cloned()
            .collect()
    }

    /// The format a mark's text writes a field in where it is not the field's own: the worksheet's
    /// cell format of a field whose axis or header writes it in another (Tableau's pane and axis
    /// formats are set apart; a tooltip takes the pane's).
    fn text_format(&self, formats: &[ValueFormat], field: &FieldUse) -> Option<String> {
        let own = self
            .sheet
            .fields
            .get(&field.instance)?
            .tableau_format
            .as_ref();
        formats
            .iter()
            .find(|f| f.instance == field.instance)
            .map(|f| &f.format)
            .filter(|f| Some(*f) != own)
            .cloned()
    }

    /// Tableau's default tooltip, as its rendered views show it: a line `Label: value` per field
    /// of the pane (the rows' and columns' headers, the measure of every axis of the shelf but
    /// the other axis of the mark's own dual axis, and every field on the marks card), the
    /// dimensions first, then the measures, each group ordered by
    /// Tableau's field reference (`[data source].[instance]`) as text; generated latitude,
    /// longitude and geometry are left out. Labels are grey and regular, values bold.
    fn default_tooltip(&mut self, layer: &Layer) -> Option<Vec<MarkTextPart>> {
        let index = layer.index;
        let model = self.sheet.model;
        let table = &self.sheet.plan.table;
        let mut uses: Vec<&FieldUse> = Vec::new();
        let mut several_axes = false;
        for (kind, shelf) in [
            (ShelfKind::Rows, &table.rows),
            (ShelfKind::Columns, &table.columns),
        ] {
            uses.extend(shelf.headers.iter().map(|h| &h.field));
            let axes: Vec<(u32, usize, &AxisPlan)> = shelf
                .slots
                .iter()
                .flat_map(|s| s.axes.iter().enumerate().map(move |(k, a)| (s.index, k, a)))
                .collect();
            let own = layer.axis.as_ref().filter(|a| a.shelf == kind);
            for (slot, k, axis) in &axes {
                // Separate axes each list their measure; of a dual axis, only the mark's own.
                let other_of_dual =
                    own.is_some_and(|a| a.slot == *slot && usize::try_from(a.axis) != Ok(*k));
                if !other_of_dual {
                    uses.push(&axis.field);
                }
            }
            several_axes |= own.is_none() && shelf.slots.iter().any(|s| s.axes.len() > 1);
        }
        uses.extend(self.sheet.coordinates.into_iter().flatten());
        uses.extend(layer.channels.iter().map(|b| &b.field));

        let mut seen = BTreeSet::new();
        let mut dimensions = Vec::new();
        let mut measures = Vec::new();
        let mut missing = Vec::new();
        // Measure Values with its names, as the chart draws it: Tableau's line for it is
        // `<measure name>: <value>`.
        let folded = self
            .measure_values
            .as_ref()
            .and_then(|mv| Some((mv.names.clone(), mv.values.clone()?)));
        for field in uses {
            if !seen.insert(&field.instance) {
                continue;
            }
            let kind = model.field(&field.field).map(|f| f.kind);
            if matches!(
                kind,
                Some(
                    FieldKind::GeneratedLatitude
                        | FieldKind::GeneratedLongitude
                        | FieldKind::GeneratedGeometry
                )
            ) {
                continue;
            }
            if matches!(kind, Some(FieldKind::MeasureNames)) && folded.is_some() {
                // Each Measure Values line is labelled by its measure's name.
                continue;
            }
            if matches!(kind, Some(FieldKind::MeasureValues)) && folded.is_some() {
                measures.push((tableau_id(model, field), field));
                continue;
            }
            if matches!(
                kind,
                Some(FieldKind::MeasureNames | FieldKind::MeasureValues)
            ) {
                missing.push(format!("`{}`", self.title(field)));
                continue;
            }
            if self.sheet.fields.key(&field.instance).is_none() {
                missing.push(format!("`{}`", self.title(field)));
                continue;
            }
            let entry = (tableau_id(model, field), field);
            if field.role == ViewRole::Dimension {
                dimensions.push(entry);
            } else {
                measures.push(entry);
            }
        }
        if !missing.is_empty() {
            self.note(
                Diagnostic::warning(
                    codes::TEMPLATE_REDUCED,
                    format!(
                        "layer {index} has Tableau's default tooltip, which shows {}: the app's tooltip lists the fields on Tooltip",
                        missing.join(", ")
                    ),
                )
                .with_support(SupportLevel::Approximate),
            );
            return None;
        }
        if several_axes {
            self.note(
                Diagnostic::warning(
                    codes::TEMPLATE_REDUCED,
                    format!("layer {index} has Tableau's default tooltip and draws on a dual axis: Tableau lists the measure of the axis a mark is on, the app's tooltip both axes' measures"),
                )
                .with_support(SupportLevel::Approximate),
            );
        }
        dimensions.sort_by(|a, b| a.0.cmp(&b.0));
        measures.sort_by(|a, b| a.0.cmp(&b.0));

        let fields: Vec<&FieldUse> = dimensions
            .into_iter()
            .chain(measures)
            .map(|(_, field)| field)
            .collect();
        if fields.is_empty() {
            return None;
        }

        let (family, size, color) = self.tooltip_font();
        let label = MarkTextStyle {
            font_family: family.clone(),
            font_size: size,
            color: Some(DEFAULT_TOOLTIP_LABEL_COLOR.to_owned()),
            ..MarkTextStyle::default()
        };
        let value = MarkTextStyle {
            bold: Some(true),
            font_family: family,
            font_size: size,
            color,
            ..MarkTextStyle::default()
        };
        let mut parts = Vec::new();
        for (k, field) in fields.into_iter().enumerate() {
            let break_line = if k == 0 { "" } else { "\n" };
            let folded = folded.as_ref().filter(|_| {
                model.field(&field.field).map(|f| f.kind) == Some(FieldKind::MeasureValues)
            });
            if let Some((names, values)) = folded {
                if !break_line.is_empty() {
                    parts.push(MarkTextPart::Text {
                        text: break_line.to_owned(),
                        style: Some(label.clone()),
                    });
                }
                parts.push(MarkTextPart::Field {
                    field: FieldUseSpec {
                        field: names.clone(),
                        continuous: false,
                    },
                    format: None,
                    style: Some(label.clone()),
                });
                parts.push(MarkTextPart::Text {
                    text: ":\t".to_owned(),
                    style: Some(label.clone()),
                });
                parts.push(MarkTextPart::Field {
                    field: FieldUseSpec {
                        field: values.clone(),
                        continuous: true,
                    },
                    format: None,
                    style: Some(value.clone()),
                });
                continue;
            }
            parts.push(MarkTextPart::Text {
                text: format!(
                    "{break_line}{}:\t",
                    tooltip_label(model, self.sheet.workbook, field)
                ),
                style: Some(label.clone()),
            });
            let format = self.text_format(&layer.value_formats, field);
            parts.push(MarkTextPart::Field {
                field: self.use_spec(field),
                format,
                style: Some(value.clone()),
            });
        }
        Some(parts)
    }

    /// The label's base font, with overrides folded in when all visible runs share one style.
    fn label_font(&mut self, layer: &Layer) -> MarkTextStyle {
        let mut unread = Vec::new();
        let mut font = layer
            .label
            .style
            .as_ref()
            .map_or_else(MarkTextStyle::default, |style| {
                mark_font(
                    style.font_size.as_deref(),
                    style.font_family.as_deref(),
                    style.font_weight.as_deref(),
                    &mut unread,
                )
            });
        self.report_unread_mark_styles(layer.index, "label", unread);
        if let Some(template) = &layer.label.template {
            let (parts, _) = without_tooltip_sheets(&template.parts);
            let (parts, _) = without_lines_outside_the_view(&parts, |_| false);
            let mut scratch = Vec::new();
            let mut styles = parts
                .iter()
                .filter(|part| visible_mark_text_part(part))
                .map(|part| mark_part_style(part, font.bold == Some(true), &mut scratch));
            if let Some(style) = styles.next()
                && styles.all(|other| other == style)
            {
                font.font_size = style.font_size.or(font.font_size);
                font.font_family = style.font_family.or(font.font_family);
                font.bold = style.bold.or(font.bold);
            }
        }
        font
    }

    /// The label text as the workbook writes it, when it differs from the default (the label
    /// fields, one per line) and every part has a place in the app; otherwise the default, with a
    /// diagnostic naming what is missing. A label writes a field in the worksheet's cell format
    /// where that is not the field's own, as its tooltip does: the default too, then.
    fn label_text(
        &mut self,
        layer: &Layer,
        fields: &[FieldUseSpec],
        font: &MarkTextStyle,
    ) -> Option<Vec<MarkTextPart>> {
        let mut default: Vec<MarkTextPart> = Vec::new();
        for (k, field) in fields.iter().enumerate() {
            if k > 0 {
                default.push(MarkTextPart::text("\n"));
            }
            default.push(MarkTextPart::field(field.clone()));
        }
        let formatted: Vec<MarkTextPart> = default
            .iter()
            .map(|part| match part {
                MarkTextPart::Field { field, style, .. } => MarkTextPart::Field {
                    field: field.clone(),
                    format: self.label_format(layer, field),
                    style: style.clone(),
                },
                other => other.clone(),
            })
            .collect();
        let formatted = (formatted != default).then_some(formatted);
        let Some(template) = layer.label.template.as_ref() else {
            return formatted;
        };
        let Some(parts) = self.mark_text(
            layer.index,
            "label",
            "the app's label shows the fields on Label, one per line",
            template,
            TextContext {
                formats: &layer.value_formats,
                label_font: Some(font),
                ..TextContext::default()
            },
        ) else {
            return formatted;
        };
        (parts != default).then_some(parts)
    }

    /// The format a label writes a field of its Label shelf in, where it is not the field's own.
    fn label_format(&self, layer: &Layer, spec: &FieldUseSpec) -> Option<String> {
        let field = layer
            .channels
            .iter()
            .filter(|b| b.channel == Channel::Label)
            .map(|b| &b.field)
            .find(|f| self.sheet.fields.key(&f.instance) == Some(spec.field.as_str()))?;
        self.text_format(&layer.value_formats, field)
    }

    /// The column instances the view holds: those on a shelf, the marks card, an axis, a
    /// reference line, a sort, a filter or a table calculation's settings (any place but the
    /// text of a label, tooltip, title, caption or annotation), and the members of Measure Values.
    /// `None` when the model has no semantics for the sheet.
    fn fields_in_view(&self) -> Option<BTreeSet<rfm_ir::NodeId>> {
        use rfm_ir::semantic::Place;
        let semantics = self.sheet.model.worksheet(&self.sheet.plan.id)?;
        let mut held: BTreeSet<rfm_ir::NodeId> = semantics
            .usages
            .iter()
            .filter(|usage| {
                !matches!(
                    usage.place,
                    Place::Tooltip { .. }
                        | Place::Label { .. }
                        | Place::Title
                        | Place::Caption
                        | Place::Annotation
                )
            })
            .filter_map(|usage| usage.field.instance.clone())
            .collect();
        if let Some(fold) = &self.sheet.plan.table.measure_fold {
            held.extend(fold.measures.iter().map(|m| m.instance.clone()));
        }
        for layer in &self.sheet.plan.layers {
            held.extend(layer.channels.iter().map(|b| b.field.instance.clone()));
        }
        Some(held)
    }

    /// A text template as mark text, when every part has a place in the app: literal text and the
    /// fields of the sheet's query, with adjacent text in one style merged. Otherwise `None` (the
    /// rest of the template when `cx.reduce`), and a warning that names what is missing and says
    /// what the app shows instead (`fallback`).
    /// Tooltips inherit unset font and color from the workbook's `all` rule; styled labels inherit
    /// from their own base. A uniform label writes its style on the base instead of the parts.
    fn mark_text(
        &mut self,
        index: u32,
        what: &str,
        fallback: &str,
        template: &rfm_ir::visual::TextTemplate,
        cx: TextContext<'_>,
    ) -> Option<Vec<MarkTextPart>> {
        let tooltip = what == "tooltip";
        let tooltip_font = tooltip.then(|| self.tooltip_font());
        let (template_parts, sheets) = without_tooltip_sheets(&template.parts);
        let (template_parts, outside) = if tooltip {
            let in_view = self.fields_in_view();
            without_lines_outside_the_view(&template_parts, |field| {
                in_view
                    .as_ref()
                    .is_some_and(|v| !v.contains(&field.instance))
                    && self.sheet.fields.key(&field.instance).is_none()
                    && !self.sheet.parameters.contains_key(&field.field)
                    && !self.sheet.constants.contains_key(&field.field)
                    && !matches!(
                        self.sheet.model.field(&field.field).map(|f| f.kind),
                        Some(
                            FieldKind::MeasureNames
                                | FieldKind::MeasureValues
                                | FieldKind::Parameter
                        )
                    )
            })
        } else {
            without_lines_outside_the_view(&template_parts, |_| false)
        };
        let (template_parts, other_axis) = if tooltip && !cx.other_axis.is_empty() {
            without_lines_outside_the_view(&template_parts, |field| {
                cx.other_axis.iter().any(|f| f.instance == field.instance)
            })
        } else {
            (template_parts, Vec::new())
        };
        if !other_axis.is_empty() {
            let mut names: Vec<String> = other_axis
                .iter()
                .map(|f| format!("`{}`", self.title(f)))
                .collect();
            names.dedup();
            self.note(
                Diagnostic::info(
                    codes::TEMPLATE_REDUCED,
                    format!(
                        "the {what} text of layer {index} leaves out the line of {}, the measure of the other axis of its dual axis, as Tableau does on the views observed",
                        names.join(", ")
                    ),
                )
                .with_support(SupportLevel::Approximate),
            );
        }
        if !outside.is_empty() {
            let names: Vec<String> = outside
                .iter()
                .map(|f| format!("`{}`", self.title(f)))
                .collect();
            self.note(
                Diagnostic::info(
                    codes::TEMPLATE_REDUCED,
                    format!(
                        "the {what} text of layer {index} leaves out the line of {}, a field the view does not hold, as Tableau does on the views observed (a line whose fields the view's own measure reads may show instead)",
                        names.join(", ")
                    ),
                )
                .with_support(SupportLevel::Approximate),
            );
        }
        if !sheets.is_empty() {
            let names: Vec<String> = sheets.iter().map(|s| format!("`{s}`")).collect();
            self.note(
                Diagnostic::warning(
                    codes::TEMPLATE_REDUCED,
                    format!(
                        "the {what} text of layer {index} shows the worksheet {} inside it, which the library does not draw: the app's {what} is the rest of the text",
                        names.join(", ")
                    ),
                )
                .with_support(SupportLevel::Approximate),
            );
        }
        let mut parts: Vec<MarkTextPart> = Vec::new();
        let mut missing: Vec<String> = Vec::new();
        let mut unread: Vec<String> = Vec::new();
        let bold_base = cx.label_font.is_some_and(|font| font.bold == Some(true));
        let styles: Vec<_> = template_parts
            .iter()
            .map(|part| {
                let mut style = mark_part_style(part, bold_base, &mut unread);
                if let Some((family, size, color)) = &tooltip_font {
                    style.font_family = style.font_family.or_else(|| family.clone());
                    style.font_size = style.font_size.or(*size);
                    style.color = style.color.or_else(|| color.clone());
                }
                (style != MarkTextStyle::default()).then_some(style)
            })
            .collect();
        let mut visible_styles = template_parts
            .iter()
            .zip(&styles)
            .filter(|(part, _)| visible_mark_text_part(part))
            .map(|(_, style)| style);
        let first = visible_styles.next();
        let keep_styles =
            tooltip || first.is_some_and(|first| visible_styles.any(|style| style != first));
        let (italic, mut underline, drops_alignment) = first
            .filter(|_| !keep_styles)
            .and_then(Option::as_ref)
            .map_or((false, false, false), |style| {
                (style.italic, style.underline, style.align.is_some())
            });
        for (part, mut style) in template_parts.iter().zip(styles) {
            if !keep_styles {
                style = None;
            } else if !tooltip
                && let Some(s) = &mut style
                && s.underline
            {
                underline |= visible_mark_text_part(part);
                s.underline = false;
                if *s == MarkTextStyle::default() {
                    style = None;
                }
            }
            match part {
                TemplatePart::Text { text, .. } => match parts.last_mut() {
                    Some(MarkTextPart::Text {
                        text: last,
                        style: last_style,
                    }) if *last_style == style => last.push_str(text),
                    _ => parts.push(MarkTextPart::Text {
                        text: text.clone(),
                        style,
                    }),
                },
                TemplatePart::Field { field, .. } => {
                    if self.sheet.fields.key(&field.instance).is_some() {
                        let format = self.text_format(cx.formats, field);
                        parts.push(MarkTextPart::Field {
                            field: self.use_spec(field),
                            format,
                            style,
                        });
                    } else if let Some(input) = self.sheet.parameters.get(&field.field) {
                        parts.push(MarkTextPart::Parameter {
                            input: input.key.clone(),
                            aliases: input.aliases.clone(),
                            style,
                        });
                    } else if let Some(text) = self.sheet.constants.get(&field.field) {
                        match parts.last_mut() {
                            Some(MarkTextPart::Text {
                                text: last,
                                style: last_style,
                            }) if *last_style == style => last.push_str(text),
                            _ => parts.push(MarkTextPart::Text {
                                text: text.clone(),
                                style,
                            }),
                        }
                    } else {
                        missing.push(format!("`{}`", self.title(field)));
                    }
                }
                TemplatePart::Placeholder { name, .. } => match cx.all_fields {
                    Some(all) if name == ALL_FIELDS => parts.extend(all.iter().cloned()),
                    _ => missing.push(format!("Tableau's value `{name}`")),
                },
            }
        }
        if !missing.is_empty() {
            self.note(
                Diagnostic::warning(
                    codes::TEMPLATE_REDUCED,
                    format!(
                        "the {what} text of layer {index} shows {}, which the app has no value for: {fallback}",
                        missing.join(", ")
                    ),
                )
                .with_support(SupportLevel::Approximate),
            );
            if !cx.reduce || parts.is_empty() {
                if !tooltip {
                    self.report_unread_mark_styles(index, what, unread);
                }
                return None;
            }
        }
        if italic {
            unread.push("italic".to_owned());
        }
        if underline {
            unread.push("underline".to_owned());
        }
        if drops_alignment && has_visible_line_break(&template_parts) {
            unread.push("its line alignment".to_owned());
        }
        self.report_unread_mark_styles(index, what, unread);
        if tooltip {
            let taken = base_style_taken(&parts);
            if !taken.is_empty() {
                self.note(
                    Diagnostic::info(
                        codes::TEXT_BASE_STYLE,
                        format!(
                            "the {what} text of layer {index} takes the library's default for tooltip text for {}: the workbook leaves it unset and Tableau's style for a run its tooltip template leaves unset is not established",
                            taken.join(", ")
                        ),
                    )
                    .with_support(SupportLevel::Approximate),
                );
            }
        }
        Some(parts)
    }

    fn report_unread_mark_styles(&mut self, index: u32, what: &str, mut unread: Vec<String>) {
        unread.sort();
        unread.dedup();
        for setting in unread {
            self.note(
                Diagnostic::info(
                    codes::TEMPLATE_REDUCED,
                    format!("the {what} text of layer {index} is drawn without {setting}"),
                )
                .with_support(SupportLevel::Approximate),
            );
        }
    }

    fn color(&mut self, layer: &Layer) -> Option<ColorSpec> {
        let plan = layer.color.as_ref();
        let bound: Vec<&FieldUse> = layer
            .channels
            .iter()
            .filter(|b| b.channel == Channel::Color)
            .map(|b| &b.field)
            .collect();
        if let Some(combination) = plan.and_then(|c| c.combination.as_ref()) {
            return self.combination(layer, combination);
        }
        if bound.len() > 1 {
            let titles: Vec<String> = bound
                .iter()
                .map(|f| format!("`{}`", self.title(f)))
                .collect();
            let titles = titles.join(", ");
            self.note(
                Diagnostic::warning(
                    codes::COLOR_COMBINATION,
                    format!(
                        "layer {} colors by the combination of {titles}, which the library cannot draw",
                        layer.index
                    ),
                )
                .with_support(SupportLevel::Unsupported),
            );
            self.block(
                Construct::ColorCombination,
                format!("color by the combination of {titles}"),
            );
        }
        let field = plan
            .and_then(|c| c.field.clone())
            .or_else(|| bound.first().map(|f| (*f).clone()));
        let Some(field) = field else {
            return plan
                .and_then(|c| c.default.as_deref())
                .filter(|c| !c.eq_ignore_ascii_case(DEFAULT_MARK_COLOR))
                .map(|c| ColorSpec::Fixed {
                    color: c.to_ascii_lowercase(),
                });
        };
        let use_spec = self.use_spec(&field);
        let scheme = plan.and_then(|c| c.scheme.as_ref());
        let shown_in_legend = self
            .sheet
            .legends
            .contains(&tableau_id(self.sheet.model, &field));
        if field.continuous {
            if self.value_type(&field) != QueryFieldType::Number {
                self.block(
                    Construct::Scheme,
                    format!(
                        "continuous color by `{}`, which is not a number",
                        self.title(&field)
                    ),
                );
            }
            return Some(match self.ramp(&field, layer, scheme) {
                Some(ramp) => ColorSpec::Ramp {
                    scale: self.scale(&field, Colors::Ramp(ramp), shown_in_legend),
                },
                // A legend shares the scale, here on the library's default ramp.
                None if shown_in_legend => ColorSpec::Ramp {
                    scale: self.scale(&field, Colors::Ramp(Ramp::default()), true),
                },
                None => ColorSpec::Field {
                    field: use_spec.field,
                    continuous: true,
                },
            });
        }
        let (assignments, palette) = match scheme {
            Some(ColorScheme::Categorical {
                palette,
                assignments,
            }) => {
                let colors = match palette {
                    Some(name) => self.workbook_palette(name, &["regular"]).unwrap_or_else(|| {
                        self.note(
                            Diagnostic::warning(
                                codes::DEFAULT_PALETTE,
                                format!(
                                    "unassigned members of `{}` take the library's default palette: the palette `{name}` is Tableau's own, and its colors are not in the workbook",
                                    self.title(&field)
                                ),
                            )
                            .with_support(SupportLevel::Approximate),
                        );
                        Vec::new()
                    }),
                    None => Vec::new(),
                };
                (assignments.as_slice(), colors)
            }
            Some(ColorScheme::Ramp { .. }) => {
                self.note(
                    Diagnostic::warning(
                        codes::DEFAULT_PALETTE,
                        format!(
                            "the ramp of discrete `{}` is drawn with the library's default palette",
                            self.title(&field)
                        ),
                    )
                    .with_support(SupportLevel::Approximate),
                );
                (&[][..], Vec::new())
            }
            None => (&[][..], Vec::new()),
        };
        if assignments.is_empty() && palette.is_empty() && !shown_in_legend {
            return Some(ColorSpec::Field {
                field: use_spec.field,
                continuous: false,
            });
        }
        let colors = Colors::Categorical {
            assignments,
            palette,
        };
        let name = self.scale(&field, colors, shown_in_legend);
        Some(ColorSpec::Categorical { scale: name })
    }

    /// The colors of a palette the workbook defines, by name and type; `None` for any other.
    fn workbook_palette(&self, name: &str, types: &[&str]) -> Option<Vec<String>> {
        self.sheet
            .palettes
            .iter()
            .find(|p| {
                p.name.as_deref() == Some(name)
                    && p.palette_type
                        .as_deref()
                        .is_some_and(|t| types.contains(&t))
            })
            .filter(|p| !p.colors.is_empty())
            .map(|p| p.colors.iter().map(|c| c.to_ascii_lowercase()).collect())
    }

    /// The continuous color ramp, or `None` with a diagnostic for the default ramp.
    /// See `crates/assemble/data/tableau-palettes/README.md` for the measured palettes and steps.
    fn ramp(
        &mut self,
        field: &FieldUse,
        layer: &Layer,
        scheme: Option<&ColorScheme>,
    ) -> Option<Ramp> {
        let ramp = self.workbook_ramp(scheme);
        match ramp {
            Ok((ramp, measured)) => {
                if let Some(steps) = ramp.steps {
                    // Keep the existing diagnostic bytes for authored ramps in saved app inputs.
                    let selection = match (measured, ramp.diverging) {
                        (true, true) => "sample the two halves of the ramp separately",
                        (true, false) => {
                            "sample the ramp at equal intervals from its start to its end"
                        }
                        (false, _) => {
                            "take the ramp's colors at equal intervals from its start to its end: that Tableau picks them so is not verified"
                        }
                    };
                    self.note(
                        Diagnostic::info(
                            codes::COLOR_RULE,
                            format!(
                                "the {steps} steps of the color ramp of `{}` on layer {} {selection}",
                                self.title(field),
                                layer.index
                            ),
                        )
                        .with_support(SupportLevel::Approximate),
                    );
                }
                Some(ramp)
            }
            Err(why) => {
                self.note(
                    Diagnostic::warning(
                        codes::DEFAULT_PALETTE,
                        format!(
                            "the color ramp of `{}` on layer {} is the library's default: {why}",
                            self.title(field),
                            layer.index
                        ),
                    )
                    .with_support(SupportLevel::Approximate),
                );
                None
            }
        }
    }

    /// The ramp and whether it uses measured colors, or why it cannot be drawn.
    fn workbook_ramp(&self, scheme: Option<&ColorScheme>) -> Result<(Ramp, bool), String> {
        let Some(ColorScheme::Ramp {
            palette,
            colors,
            diverging,
            steps,
            reversed,
            min,
            max,
            center,
            full_range,
            // Totals are drawn by no app sheet, so whether they count toward the range is moot.
            include_totals: _,
        }) = scheme
        else {
            return Err(if scheme.is_some() {
                "the workbook gives it a categorical palette".to_owned()
            } else {
                "the workbook sets no ramp, and Tableau's automatic ramp is not known".to_owned()
            });
        };
        let mut measured = false;
        let (mut colors, diverging) = if !colors.is_empty() {
            (
                colors.iter().map(|c| c.to_ascii_lowercase()).collect(),
                *diverging,
            )
        } else if let Some(name) = palette {
            let sequential = self.workbook_palette(name, &["ordered-sequential"]);
            let diverging = self.workbook_palette(name, &["ordered-diverging"]);
            match (sequential, diverging) {
                (Some(colors), _) => (colors, Some(false)),
                (None, Some(colors)) => (colors, Some(true)),
                (None, None) => {
                    let workbook_has_name = self
                        .sheet
                        .palettes
                        .iter()
                        .any(|p| p.name.as_deref() == Some(name));
                    let Some(row) = TABLEAU_RAMPS
                        .iter()
                        .find(|row| !workbook_has_name && row.name == name)
                    else {
                        return Err(format!(
                            "the palette `{name}` is Tableau's own, and its colors are not in the workbook"
                        ));
                    };
                    measured = true;
                    (
                        row.colors.iter().map(|&color| color.to_owned()).collect(),
                        Some(row.diverging),
                    )
                }
            }
        } else {
            return Err("the workbook gives the ramp no colors".to_owned());
        };
        let Some(diverging) = diverging else {
            return Err("the workbook does not say whether the ramp diverges".to_owned());
        };
        if let Some(bad) = colors.iter().find(|c| !is_hex_color(c)) {
            return Err(format!("its color `{bad}` is not a hex color"));
        }
        if diverging && (colors.len() < 3 || colors.len() % 2 == 0) {
            return Err(format!(
                "a diverging ramp of {} colors has no middle color",
                colors.len()
            ));
        }
        if colors.len() < 2 {
            return Err("a ramp of one color".to_owned());
        }
        if *reversed {
            colors.reverse();
        }
        let number = |what: &str, written: &Option<String>| match written {
            None => Ok(None),
            Some(s) => s
                .trim()
                .parse::<f64>()
                .ok()
                .filter(|v| v.is_finite())
                .map(Some)
                .ok_or_else(|| format!("its {what} `{s}` is not a number")),
        };
        let center = if diverging {
            number("center", center)?
        } else if center.is_some() {
            return Err("a sequential ramp with a center".to_owned());
        } else {
            None
        };
        if steps.is_some_and(|s| s < 2) {
            return Err("a stepped ramp of fewer than two steps".to_owned());
        }
        Ok((
            Ramp {
                diverging,
                colors,
                min: number("start", min)?,
                max: number("end", max)?,
                center,
                full_range: diverging && *full_range,
                steps: *steps,
            },
            measured,
        ))
    }

    fn mark_field(&mut self, channel: LegendChannel, field: &FieldUse) {
        let entry = (
            channel,
            self.key(field),
            tableau_id(self.sheet.model, field),
        );
        if !self.out.mark_fields.contains(&entry) {
            self.out.mark_fields.push(entry);
        }
    }

    /// Declares the color scale of a layer's color field; one per field per sheet.
    fn scale(&mut self, field: &FieldUse, colors: Colors<'_>, shared: bool) -> String {
        let key = self.key(field);
        if let Some(existing) = self
            .out
            .scales
            .iter()
            .find(|s| s.field == key && s.combination.is_empty())
        {
            return existing.name.clone();
        }
        let title = self.title(field);
        let (assignments, palette, ramp) = match colors {
            Colors::Categorical {
                assignments,
                palette,
            } => (assignments, palette, None),
            Colors::Ramp(ramp) => (&[][..], Vec::new(), Some(ramp)),
        };
        let mut assign = BTreeMap::new();
        // Measure Names is colored by its members' titles, which the chart's rows hold.
        let measure_names = self
            .measure_values
            .as_ref()
            .filter(|mv| mv.names == key)
            .map(|mv| mv.members.clone());
        for assignment in assignments {
            match literal::member(&assignment.member) {
                Some(member) => {
                    let mut member = member.member_key();
                    if let Some(members) = &measure_names {
                        match members.iter().find(|m| m.key == member) {
                            Some(m) => member.clone_from(&m.title),
                            None => continue,
                        }
                    }
                    assign.insert(member, assignment.value.to_ascii_lowercase());
                }
                None => self.note(
                    Diagnostic::warning(
                        codes::MEMBER_LITERAL,
                        format!(
                            "color member `{}` of `{title}` is not a literal",
                            assignment.member
                        ),
                    )
                    .with_support(SupportLevel::Approximate),
                ),
            }
        }
        let members = if ramp.is_some() {
            Vec::new()
        } else if let Some(members) = &measure_names {
            members
                .iter()
                .map(|m| serde_json::Value::String(m.title.clone()))
                .collect()
        } else {
            self.order(field).map(|l| l.members).unwrap_or_default()
        };
        let base = format!("{key} colors");
        let name = self
            .names
            .values
            .claim(&camel(&base, "colors"), "Scale", "");
        let file = if shared {
            let stem = kebab(&base, "colors");
            self.names.files.claim(&format!("sheets/{stem}"), "", "-")
        } else {
            self.sheet.file.to_owned()
        };
        self.out.scales.push(ScaleModule {
            name: name.clone(),
            file,
            sheet: self.sheet.plan.id.clone(),
            query: self.sheet.query.to_owned(),
            field: key,
            members,
            assign,
            palette,
            ramp,
            combination: Vec::new(),
            title: self.legend_title(field),
        });
        self.out
            .scale_fields
            .insert(name.clone(), tableau_id(self.sheet.model, field));
        name
    }

    /// The title the workbook gives the field's color legend (`legend-title-text`), when any.
    fn legend_title(&self, field: &FieldUse) -> Option<String> {
        let id = tableau_id(self.sheet.model, field);
        let worksheet = self
            .sheet
            .workbook
            .worksheets
            .iter()
            .find(|w| w.id == self.sheet.plan.id)?;
        worksheet
            .style
            .iter()
            .filter(|rule| rule.element == "legend-title-text")
            .flat_map(|rule| &rule.formats)
            .find(|f| f.attr == "color" && f.field.as_deref() == Some(id.as_str()))?
            .value
            .clone()
    }

    /// Color by the combination of several discrete fields: a categorical scale over the
    /// combinations, assigned as the workbook assigns them.
    fn combination(&mut self, layer: &Layer, combination: &ColorCombination) -> Option<ColorSpec> {
        let titles: Vec<String> = combination
            .fields
            .iter()
            .map(|f| format!("`{}`", self.title(f)))
            .collect();
        let titles = titles.join(", ");
        if let Some(field) = combination.fields.iter().find(|f| f.continuous) {
            let title = self.title(field);
            self.block(
                Construct::ColorCombination,
                format!("color by the combination of {titles}, with `{title}` continuous"),
            );
            return None;
        }
        let keys: Vec<String> = combination.fields.iter().map(|f| self.key(f)).collect();
        if let Some(existing) = self.out.scales.iter().find(|s| s.combination == keys) {
            return Some(ColorSpec::Categorical {
                scale: existing.name.clone(),
            });
        }
        let palette = match &combination.palette {
            Some(name) => self.workbook_palette(name, &["regular"]).unwrap_or_else(|| {
                self.note(
                    Diagnostic::warning(
                        codes::DEFAULT_PALETTE,
                        format!(
                            "unassigned combinations of {titles} take the library's default palette: the palette `{name}` is Tableau's own, and its colors are not in the workbook"
                        ),
                    )
                    .with_support(SupportLevel::Approximate),
                );
                Vec::new()
            }),
            None => Vec::new(),
        };
        let mut assign = BTreeMap::new();
        for assignment in &combination.assignments {
            let members: Option<Vec<String>> = assignment
                .members
                .iter()
                .map(|m| literal::member(m).map(|m| m.member_key()))
                .collect();
            match members {
                Some(members) if members.len() == keys.len() => {
                    assign.insert(members.join("\n"), assignment.value.to_ascii_lowercase());
                }
                _ => self.note(
                    Diagnostic::warning(
                        codes::MEMBER_LITERAL,
                        format!(
                            "color combination ({}) of {titles} is not one literal per field",
                            assignment.members.join(", ")
                        ),
                    )
                    .with_support(SupportLevel::Approximate),
                ),
            }
        }
        self.note(
            Diagnostic::info(
                codes::COLOR_RULE,
                format!(
                    "layer {} colors by the combination of {titles}: unassigned combinations take palette colors in the order they first appear in the rows, an assumed rule",
                    layer.index
                ),
            )
            .with_support(SupportLevel::Approximate),
        );
        let base = format!("{} colors", keys.join(" "));
        let name = self
            .names
            .values
            .claim(&camel(&base, "colors"), "Scale", "");
        // Tableau's legend zone of a combination names its first field.
        let legend_field = tableau_id(self.sheet.model, &combination.fields[0]);
        let file = if self.sheet.legends.contains(&legend_field) {
            let stem = kebab(&base, "colors");
            self.names.files.claim(&format!("sheets/{stem}"), "", "-")
        } else {
            self.sheet.file.to_owned()
        };
        self.out.scales.push(ScaleModule {
            name: name.clone(),
            file,
            sheet: self.sheet.plan.id.clone(),
            query: self.sheet.query.to_owned(),
            field: keys[0].clone(),
            members: Vec::new(),
            assign,
            palette,
            ramp: None,
            combination: keys,
            title: None,
        });
        self.out.scale_fields.insert(name.clone(), legend_field);
        Some(ColorSpec::Categorical { scale: name })
    }

    /// A header's member order when it is not the data's: a list ([`Self::order`]), or one the
    /// library computes from the rows: alphabetic, a number's in the data source's order, or by a
    /// field whose value per member the rows give ([`Self::field_sort`]). `enclosing` are the
    /// headers before it on its shelf.
    fn header_order(
        &mut self,
        field: &FieldUse,
        enclosing: &[&NodeId],
    ) -> (Option<MemberList>, Option<HeaderSort>) {
        let ordering = self
            .sheet
            .plan
            .orders
            .iter()
            .find(|o| o.field.instance == field.instance)
            .map(|o| (&o.order, o.source));
        match ordering.map(|(order, _)| order) {
            Some(&Ordering::Alphabetic { direction }) => {
                (None, Some(HeaderSort::Member { direction }))
            }
            Some(Ordering::ByField {
                direction,
                using,
                nested,
                toolbar,
            }) => {
                let (direction, using, nested) = (*direction, using.clone(), *nested);
                // Tableau's toolbar sort is the reverse of its ascending one, ties included; the sort
                // dialog's keeps ties ascending in either direction.
                let ties = (*toolbar && direction == Direction::Descending).then_some(direction);
                let sort = self.field_sort(field, enclosing, direction, &using, nested, ties);
                (None, sort)
            }
            Some(&Ordering::DataSource { direction }) => {
                let sorted = ordering.is_some_and(|(_, source)| source != OrderSource::Default);
                self.natural_order(field, direction, sorted)
            }
            None => self.natural_order(field, Direction::Ascending, false),
            Some(Ordering::Manual { .. }) => (self.order(field), None),
        }
    }

    /// A header in its members' natural order: a weekday's list, or the members by value. The
    /// query's rows come in no order, so a natural order the workbook sets (`sorted`), any one
    /// reversed, and numbers (a rank, `INDEX()`, a year), which Tableau draws ascending in the data
    /// source's order, are sorted by value; text by default keeps the rows' order, except a column
    /// of text with aliases read through the older Excel connector, which Tableau orders by its
    /// aliases (the library sorts aliased text by label).
    fn natural_order(
        &mut self,
        field: &FieldUse,
        direction: Direction,
        sorted: bool,
    ) -> (Option<MemberList>, Option<HeaderSort>) {
        let aliased = self
            .sheet
            .fields
            .get(&field.instance)
            .is_some_and(|f| f.value_type == QueryFieldType::String && !f.aliases.is_empty())
            && self.legacy_excel_column(field);
        match self.order(field) {
            Some(list) => (Some(list), None),
            None if sorted
                || aliased
                || direction == Direction::Descending
                || self.value_type(field) == QueryFieldType::Number =>
            {
                (None, Some(HeaderSort::Member { direction }))
            }
            None => (None, None),
        }
    }

    /// Whether the field is a column of the data source (not a calculation) read through the
    /// older Excel connector (`excel`, alone or as the only kind inside a federated connection).
    /// Tableau draws such a column's aliased members in their aliases' order; through the newer
    /// connectors (`excel-direct`, text, extracts) it keeps the members' own order.
    fn legacy_excel_column(&self, field: &FieldUse) -> bool {
        let model = self.sheet.model;
        let Some(base) = model
            .instance(&field.instance)
            .and_then(|i| i.field.as_ref())
            .and_then(|f| model.field(f))
        else {
            return false;
        };
        let Some(ds) = self
            .sheet
            .workbook
            .datasources
            .iter()
            .find(|ds| ds.name == base.datasource)
        else {
            return false;
        };
        let raw = ds
            .columns
            .iter()
            .find(|c| c.name == base.name)
            .is_some_and(|c| c.calculation.is_none());
        let legacy =
            |class: &ConnectionClass| matches!(class, ConnectionClass::Unknown(c) if c == "excel");
        raw && ds.connection.as_ref().is_some_and(|c| match &c.class {
            ConnectionClass::Federated => {
                !c.named_connections.is_empty()
                    && c.named_connections
                        .iter()
                        .all(|n| legacy(&n.connection.class))
            }
            class => legacy(class),
        })
    }

    /// A header sorted by a field, where the query's rows give the field's value per member: each
    /// member (with the headers enclosing it, for a nested order) is one row, or the rows are finer
    /// or at several grains and the field's aggregate is a sum, count, minimum or maximum; or
    /// else where the query returns the value per member as a column of its own
    /// ([`OrderField`]), the same on every row of the member. Never a guess: an average, a
    /// distinct count, a ratio or a table calculation over finer rows, a field the query does not
    /// return: draw the rows' order and leave a note instead.
    ///
    /// Over the whole view, the value is the member's over every pane; nested, over the panes of
    /// one combination of the enclosing headers, which is Tableau's nested sort.
    fn field_sort(
        &mut self,
        field: &FieldUse,
        enclosing: &[&NodeId],
        direction: Direction,
        using: &FieldUse,
        nested: bool,
        ties: Option<Direction>,
    ) -> Option<HeaderSort> {
        let nested = nested && !enclosing.is_empty();
        let column = self.sort_column(&using.instance);
        let several_grains = self.sheet.grain.is_some();
        let finer = several_grains || {
            let mut member: BTreeSet<&NodeId> = BTreeSet::from([&field.instance]);
            if nested {
                member.extend(enclosing.iter().copied());
            }
            // Measure Names folds a row's columns; it does not divide the query's rows.
            let plan = &self.sheet.plan;
            if let Some(names) = plan
                .table
                .measure_fold
                .as_ref()
                .and_then(|f| f.names.as_ref())
            {
                member.insert(&names.instance);
            }
            self.sheet
                .plan
                .layers
                .iter()
                .flat_map(|l| &l.detail)
                .any(|d| !member.contains(d))
        };
        let refused = match &column {
            None => Some("the query does not return"),
            Some((_, instance)) if several_grains && self.combined(instance).is_none() => {
                Some("rows of several grains do not give")
            }
            Some((_, instance)) if finer && self.combined(instance).is_none() => {
                Some("its aggregate over the query's finer rows does not give")
            }
            Some(_) => None,
        };
        if refused.is_some()
            && let Some(order) = self.sheet.order_values.iter().find(|o| {
                o.header == field.instance
                    && same_aggregate(&o.using, &using.instance)
                    && if nested {
                        o.enclosing.iter().eq(enclosing.iter().copied())
                    } else {
                        o.enclosing.is_empty()
                    }
            })
        {
            // Every row of a member holds its value: their maximum is it, where a sum would
            // multiply it by the member's rows.
            return Some(HeaderSort::Field {
                field: order.key.clone(),
                aggregate: Some(SortAggregate::Max),
                direction,
                nested,
                ties,
            });
        }
        if let Some(reason) = refused {
            let title = self.title(field);
            let by = display_name(self.sheet.model, using);
            self.note(
                Diagnostic::info(
                    codes::ORDER_VALUE_PER_MEMBER,
                    format!(
                        "the order of `{title}` by `{by}` needs its value per member, which {reason}: its members are drawn in the order of the query's rows"
                    ),
                )
                .with_support(SupportLevel::Approximate),
            );
            return None;
        }
        let (key, instance) = column?;
        let aggregate = if finer {
            self.combined(&instance).flatten()
        } else {
            None
        };
        Some(HeaderSort::Field {
            field: key,
            aggregate,
            direction,
            nested,
            ties,
        })
    }

    /// The query's column for the field a header is sorted by, and its instance. The plan may name
    /// the field as a discrete pill (`:ok`) where the query has it continuous (`:qk`), or the
    /// reverse: the same aggregate either way.
    fn sort_column(&self, instance: &NodeId) -> Option<(String, NodeId)> {
        let swapped = swapped_aggregate(instance);
        self.sheet
            .fields
            .as_slice()
            .iter()
            .find(|f| f.instance == *instance)
            .or_else(|| {
                let swapped = swapped?;
                self.sheet
                    .fields
                    .as_slice()
                    .iter()
                    .find(|f| f.instance.as_str() == swapped)
            })
            .map(|f| (f.key.clone(), f.instance.clone()))
    }

    /// How a measure's values over finer rows combine into its value over a member: `Some(None)`
    /// by their sum (a sum or a count), `Some(Some(_))` by their minimum or maximum; `None` when
    /// they do not.
    fn combined(&self, instance: &NodeId) -> Option<Option<SortAggregate>> {
        let instance = self.sheet.model.instance(instance)?;
        if !instance.table_calcs.is_empty() {
            return None;
        }
        match instance.derivation {
            InstanceDerivation::Aggregate {
                function: AggregateFunction::Sum | AggregateFunction::Count,
            } => Some(None),
            InstanceDerivation::Aggregate {
                function: AggregateFunction::Min,
            } => Some(Some(SortAggregate::Min)),
            InstanceDerivation::Aggregate {
                function: AggregateFunction::Max,
            } => Some(Some(SortAggregate::Max)),
            _ => None,
        }
    }

    /// The member order of a discrete field when it is not the data's: a manual order, as values,
    /// or the weekdays from the data source's first day of the week.
    fn order(&mut self, field: &FieldUse) -> Option<MemberList> {
        let Some(order) = self
            .sheet
            .plan
            .orders
            .iter()
            .find(|o| o.field.instance == field.instance)
        else {
            return self.weekday_order(field);
        };
        match &order.order {
            Ordering::DataSource { direction } => {
                let mut days = self.weekday_order(field)?;
                if *direction == Direction::Descending {
                    days.members.reverse();
                }
                Some(days)
            }
            Ordering::Manual { direction, members } => {
                let mut values = Vec::with_capacity(members.len());
                let mut others_at = None;
                for member in members {
                    if member == ALL_OTHERS {
                        others_at.get_or_insert(values.len());
                        continue;
                    }
                    match literal::member(member) {
                        Some(literal) => values.push(literal.to_value()),
                        None => {
                            let title = self.title(field);
                            self.note(
                                Diagnostic::warning(
                                    codes::MEMBER_LITERAL,
                                    format!(
                                        "member `{member}` of the order of `{title}` is not a literal: it is left out of the order"
                                    ),
                                )
                                .with_support(SupportLevel::Approximate),
                            );
                        }
                    }
                }
                let mut others_at = others_at.unwrap_or(values.len());
                if *direction == Direction::Descending {
                    values.reverse();
                    others_at = values.len() - others_at;
                }
                (!values.is_empty()).then_some(MemberList {
                    members: values,
                    others_at,
                })
            }
            Ordering::Alphabetic { .. } | Ordering::ByField { .. } => {
                let title = self.title(field);
                self.note(
                    Diagnostic::info(
                        codes::ORDER_FROM_DATA,
                        format!("members of `{title}` are drawn in the order of the query's rows"),
                    )
                    .with_support(SupportLevel::Approximate),
                );
                None
            }
        }
    }

    /// A weekday's headers in Tableau's order: from the data source's first day of the week, the
    /// day numbered `n` at `(n - S + 7) mod 7`. The column carries Tableau's number (Sunday = 1)
    /// and the query returns Sunday first, so a week that starts on Sunday needs no order.
    fn weekday_order(&self, field: &FieldUse) -> Option<MemberList> {
        let model = self.sheet.model;
        let instance = model.instance(&field.instance)?;
        if !matches!(
            instance.derivation,
            InstanceDerivation::DatePart {
                part: DatePart::Weekday
            }
        ) {
            return None;
        }
        let start = model
            .datasources
            .iter()
            .find(|d| d.name == instance.datasource)?
            .start_of_week
            .as_deref()
            .and_then(DayOfWeek::from_name)
            .filter(|d| *d != DayOfWeek::Sunday)?;
        let first = usize::from(start.number()) - 1;
        Some(MemberList::complete(
            (0..7)
                .map(|i| serde_json::Value::from((first + i) % 7 + 1))
                .collect(),
        ))
    }

    fn axis(&mut self, axis: &AxisPlan) -> Option<AxisSpec> {
        let field_title = self.title(&axis.field);
        let (title, untitled) = match axis.title.authored.as_deref() {
            Some("") => (None, true),
            Some(t) if t != field_title => (Some(t.to_owned()), false),
            _ => (None, false),
        };
        let saved_view = crate::map::saved_view(self.sheet.model, axis);
        if saved_view {
            self.note(
                Diagnostic::warning(
                    codes::PLAN_SETTING,
                    format!("the map view saved on the axis of `{field_title}` is not carried: its range is automatic"),
                )
                .with_support(SupportLevel::Approximate),
            );
        }
        let mut bound = |text: &str| {
            let parsed = literal::axis_bound(text);
            if parsed.is_none() {
                self.note(
                    Diagnostic::warning(
                        codes::AXIS_BOUND,
                        format!("axis bound `{text}` of `{field_title}` is not a number or a date"),
                    )
                    .with_support(SupportLevel::Approximate),
                );
            }
            parsed
        };
        let (min, max, exclude_zero) = match &axis.range {
            AxisRange::Automatic { include_zero } => (None, None, !include_zero),
            AxisRange::Fixed { .. } if saved_view => (None, None, false),
            AxisRange::Fixed { min, max } => (bound(min), bound(max), false),
            AxisRange::FixedMin { min } => (bound(min), None, false),
            AxisRange::FixedMax { max } => (None, bound(max), false),
        };
        let mut dropped = Vec::new();
        let ticks = axis
            .ticks
            .as_ref()
            .and_then(|t| axis_ticks(t, &mut dropped));
        if axis.title.subtitle.is_some() {
            dropped.push("subtitle");
        }
        for setting in dropped {
            self.note(
                Diagnostic::warning(
                    codes::PLAN_SETTING,
                    format!("the {setting} of the axis of `{field_title}` is not carried: the library's applies"),
                )
                .with_support(SupportLevel::Approximate),
            );
        }
        let mut lines = axis.lines.clone();
        for line in [&mut lines.ruler, &mut lines.grid, &mut lines.zero] {
            self.check_pattern(
                line.as_ref(),
                &format!("a line of the axis of `{field_title}`"),
            );
            if let Some(LineFormat::Drawn { pattern, .. }) = line {
                *pattern = drawn_pattern(pattern.as_deref()).map(str::to_owned);
            }
        }
        // The library draws a ruler at its width; grid and zero lines at 1 px.
        for line in [&mut lines.grid, &mut lines.zero] {
            self.check_width(
                line.as_ref(),
                &format!("a line of the axis of `{field_title}`"),
            );
            if let Some(LineFormat::Drawn { width, .. }) = line {
                *width = None;
            }
        }
        // Tableau keeps a hidden axis's grid lines under its default theme (drill, hr). Under a
        // named theme the default is unestablished for most: one (twoeras, `custom`) draws none
        // under a hidden axis, and `clean` (seattle) draws none under any axis.
        let theme = self.theme();
        if lines.grid.is_none() && (theme == Some("clean") || (!axis.visible && theme.is_some())) {
            lines.grid = Some(LineFormat::Hidden);
        }
        let spec = AxisSpec {
            field: self.key(&axis.field),
            title,
            untitled,
            hidden: !axis.visible,
            min,
            max,
            exclude_zero: exclude_zero
                && self.value_type(&axis.field) == QueryFieldType::Number
                && axis.scale == AxisScale::Linear,
            independent: axis.range_scope == RangeScope::Independent,
            reversed: axis.reversed,
            log: axis.scale == AxisScale::Logarithmic,
            ticks,
            lines,
            size: axis.size,
        };
        let default = spec.title.is_none()
            && !spec.untitled
            && !spec.hidden
            && spec.min.is_none()
            && spec.max.is_none()
            && !spec.exclude_zero
            && !spec.independent
            && !spec.reversed
            && !spec.log
            && spec.ticks.is_none()
            && spec.lines.is_default()
            && spec.size.is_none();
        (!default).then_some(spec)
    }
}

/// The width in pixels of a line of Tableau's mark size `size` (the slider's value as written):
/// `1 + 2.2 * size`, fitted to the widths Tableau draws, and no thinner than 1.25 px, between the
/// 1 and 1.5 px Tableau draws at the slider's minimum (see `docs/spikes/chart-fidelity.md`).
fn line_width(size: f64) -> f64 {
    (1.0 + 2.2 * size).clamp(1.25, 24.0)
}

/// The base colour for styled runs. On the legacy single-style path, use the template's first
/// coloured field or part before the worksheet's label colour.
fn label_color(
    label: &rfm_ir::visual::LabelPlan,
    lowered: Option<&[MarkTextPart]>,
) -> Option<String> {
    use rfm_ir::visual::TemplatePart;
    let parts = label.template.as_ref().map_or(&[][..], |t| &t.parts[..]);
    fn color_of(p: &TemplatePart) -> Option<&str> {
        match p {
            TemplatePart::Text { style, .. }
            | TemplatePart::Field { style, .. }
            | TemplatePart::Placeholder { style, .. } => style.color.as_deref(),
        }
    }
    let styled = lowered.is_some_and(|parts| {
        parts.iter().any(|part| match part {
            MarkTextPart::Text { style, .. }
            | MarkTextPart::Field { style, .. }
            | MarkTextPart::Parameter { style, .. } => style.is_some(),
        })
    });
    let from_template = if styled {
        None
    } else {
        parts
            .iter()
            .filter(|p| matches!(p, TemplatePart::Field { .. }))
            .find_map(color_of)
            .or_else(|| parts.iter().find_map(color_of))
    };
    let (color, opacity) = split_color(from_template.or(label.color.as_deref())?)?;
    opacity.is_none().then_some(color)
}

/// The share of its band a bar or a Gantt tick of Tableau's mark size fills: half the size, at most
/// the whole band; Tableau's default (no size written) is three quarters.
fn bar_band(size: Option<f64>) -> f64 {
    size.map_or(0.75, |s| (s / 2.0).clamp(0.05, 1.0))
}

/// What a shelf holds, for the rules that size a mark by its band.
#[derive(PartialEq)]
enum ShelfHolds {
    Continuous,
    Discrete,
    Empty,
}

fn shelf_kind(shelf: &ShelfPlan) -> ShelfHolds {
    if !shelf.slots.is_empty() {
        ShelfHolds::Continuous
    } else if !shelf.headers.is_empty() {
        ShelfHolds::Discrete
    } else {
        ShelfHolds::Empty
    }
}

/// A pie's diameter as a share of its cell's shorter side, for Tableau's mark size: half the size,
/// within a pixel of the four donuts of one sample (sizes 0.60 to 0.89, cells 126 to 142 px).
/// Rounded to four places: the size is read in single precision, and a ten-thousandth of a cell is
/// far below a pixel.
fn pie_diameter(size: f64) -> f64 {
    (size * 5000.0).round() / 10000.0
}

/// A circle's diameter as a share of its band (the distance from one member of a discrete axis
/// to the next, or the pane's side along an empty shelf), for Tableau's mark size: half the size,
/// as for a bar and a pie, at most the whole band; half the band where no size is written. Within
/// a tenth of a pixel on five zones of two workbooks (sizes 0.89 and 1.68, bands 19 and 38 px) and
/// a pixel on a sixth; the default within a pixel on three zones of two workbooks (see
/// `docs/spikes/chart-fidelity.md`). Rounded to four places, as a pie's is.
fn circle_band(size: Option<f64>) -> f64 {
    size.map_or(0.5, |s| ((s * 5000.0).round() / 10000.0).clamp(0.05, 1.0))
}

/// The major ticks an axis sets: none shown (`major-show='false'`), or a fixed spacing
/// (`major-spacing`, in `major-units` on a date axis) through `major-origin`. A spacing that is not
/// a finite positive number (`inf` is written), or a unit with no calendar step in the library,
/// leaves the automatic ticks; the caller says so.
fn axis_ticks(
    ticks: &rfm_ir::visual::TickSpacing,
    dropped: &mut Vec<&'static str>,
) -> Option<AxisTicks> {
    if ticks.major_visible == Some(false) {
        return Some(AxisTicks::None);
    }
    let spacing = ticks.major_spacing.as_deref()?;
    let step = spacing
        .trim()
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite() && *v > 0.0);
    let unit = match ticks.major_units.as_deref() {
        None => Ok(None),
        Some("years") => Ok(Some(TickUnit::Year)),
        Some("quarters") => Ok(Some(TickUnit::Quarter)),
        Some("months") => Ok(Some(TickUnit::Month)),
        Some("weeks") => Ok(Some(TickUnit::Week)),
        Some("days") => Ok(Some(TickUnit::Day)),
        Some(_) => Err(()),
    };
    let (Some(step), Ok(unit)) = (step, unit) else {
        dropped.push("tick spacing");
        return None;
    };
    let origin = ticks.major_origin.as_deref().and_then(literal::axis_bound);
    Some(AxisTicks::Fixed { step, origin, unit })
}

/// The font attributes of a label's base or a text run as the app takes them.
fn mark_font(
    size: Option<&str>,
    family: Option<&str>,
    weight: Option<&str>,
    unread: &mut Vec<String>,
) -> MarkTextStyle {
    let font_size = size.and_then(|s| {
        let size = s
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite() && *v > 0.0);
        if size.is_none() {
            unread.push(format!("the font size `{s}`"));
        }
        size
    });
    let bold = weight.and_then(|w| {
        let bold = match w.trim() {
            "normal" => Some(false),
            "bold" => Some(true),
            number => number
                .parse::<f64>()
                .ok()
                .filter(|v| v.is_finite())
                .map(|v| v >= 600.0),
        };
        if bold.is_none() {
            unread.push(format!("the font weight `{w}`"));
        }
        bold
    });
    MarkTextStyle {
        font_size,
        font_family: family.map(str::to_owned),
        bold,
        ..MarkTextStyle::default()
    }
}

fn visible_mark_text_part(part: &TemplatePart) -> bool {
    !matches!(part, TemplatePart::Text { text, .. } if text.trim().is_empty())
}

// Visible content can surround a newline within one run or across runs.
fn has_visible_line_break(parts: &[TemplatePart]) -> bool {
    let mut visible = false;
    let mut after_break = false;
    for part in parts {
        match part {
            TemplatePart::Text { text, .. } => {
                for c in text.chars() {
                    match c {
                        '\n' => after_break |= visible,
                        c if c.is_whitespace() => {}
                        _ if after_break => return true,
                        _ => visible = true,
                    }
                }
            }
            TemplatePart::Field { .. } if after_break => return true,
            TemplatePart::Field { .. } => visible = true,
            TemplatePart::Placeholder { .. } => {}
        }
    }
    false
}

fn mark_part_style(
    part: &TemplatePart,
    bold_base: bool,
    unread: &mut Vec<String>,
) -> MarkTextStyle {
    match part {
        TemplatePart::Text { style, .. } | TemplatePart::Field { style, .. } => {
            mark_text_style(style, bold_base, unread)
        }
        TemplatePart::Placeholder { .. } => MarkTextStyle::default(),
    }
}

/// A template part's style as mark text takes it; what it cannot read goes to `unread`.
fn mark_text_style(
    style: &rfm_ir::visual::TextStyle,
    bold_base: bool,
    unread: &mut Vec<String>,
) -> MarkTextStyle {
    let weight = style.bold.map(|b| if b { "bold" } else { "normal" });
    let font = mark_font(
        style.font_size.as_deref(),
        style.font_name.as_deref(),
        weight,
        unread,
    );
    let color = style.color.as_deref().and_then(|c| {
        let hex = split_color(c).filter(|(_, opacity)| opacity.is_none());
        if hex.is_none() {
            unread.push(format!("the color `{c}`"));
        }
        hex.map(|(hex, _)| hex)
    });
    let align = style.alignment.as_deref().and_then(|a| {
        let align = match a {
            "0" | "left" => Some(TextAlign::Left),
            "1" | "center" => Some(TextAlign::Center),
            "2" | "right" => Some(TextAlign::Right),
            _ => None,
        };
        if align.is_none() {
            unread.push(format!("the alignment `{a}`"));
        }
        align
    });
    MarkTextStyle {
        bold: font.bold.filter(|bold| *bold != bold_base),
        italic: style.italic == Some(true),
        underline: style.underline == Some(true),
        color,
        align,
        ..font
    }
}

/// The parts of the library's base text style that the visible pieces of mark text take because
/// neither the template nor the workbook sets them, described for a diagnostic.
fn base_style_taken(parts: &[MarkTextPart]) -> Vec<&'static str> {
    let styles: Vec<Option<&MarkTextStyle>> = parts
        .iter()
        .filter_map(|p| match p {
            MarkTextPart::Text { text, style } => {
                (!text.trim().is_empty()).then_some(style.as_ref())
            }
            MarkTextPart::Field { style, .. } | MarkTextPart::Parameter { style, .. } => {
                Some(style.as_ref())
            }
        })
        .collect();
    let mut out = Vec::new();
    if styles
        .iter()
        .any(|s| s.is_none_or(|s| s.font_size.is_none()))
    {
        out.push("its font size (13 px)");
    }
    if styles.iter().any(|s| s.is_none_or(|s| s.color.is_none())) {
        out.push("its color (#333333)");
    }
    if styles
        .iter()
        .any(|s| s.is_none_or(|s| s.font_family.is_none()))
    {
        out.push("its font (Tableau Book)");
    }
    out
}

/// A color as `#rrggbb` and its opacity: `None` when opaque. Tableau writes `#rrggbbaa` for a
/// color that is not.
fn split_color(written: &str) -> Option<(String, Option<f64>)> {
    let hex = written.trim().strip_prefix('#')?;
    if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let color = format!("#{}", hex.get(..6)?.to_ascii_lowercase());
    match hex.len() {
        6 => Some((color, None)),
        8 => {
            let alpha = u8::from_str_radix(hex.get(6..)?, 16).ok()?;
            let opacity = (f64::from(alpha) / 255.0 * 100.0).round() / 100.0;
            Some((color, (alpha < 255).then_some(opacity)))
        }
        _ => None,
    }
}

/// The field of the axis a layer draws on.
fn axis_field<'p>(plan: &'p WorksheetPlan, layer: &Layer) -> Option<&'p FieldUse> {
    let at = layer.axis.as_ref()?;
    let shelf = match at.shelf {
        ShelfKind::Rows => &plan.table.rows,
        ShelfKind::Columns => &plan.table.columns,
    };
    let slot = shelf.slots.iter().find(|s| s.index == at.slot)?;
    slot.axes
        .get(usize::try_from(at.axis).ok()?)
        .map(|a| &a.field)
}

/// The table's fill as CSS: Tableau's "None" (an alpha of `00`) is `transparent`, so that the
/// dashboard shows through as it does in Tableau; any other colour as the plan has it.
fn background(colour: &str) -> String {
    if colour.len() == 9 && colour.ends_with("00") {
        "transparent".to_owned()
    } else {
        colour.to_owned()
    }
}

/// The line Tableau's clean theme draws round each pane, declared nowhere in the workbook: on all
/// 20 viz zones of the one sample with that theme (seattle) and on none of the others' 113.
const CLEAN_PANE_BORDER: &str = "#d7d7d7";

/// The dividers Tableau draws across a chart's panes, from the shelves' formats. Measured on the
/// rendered evidence of three workbooks:
///
/// - A shelf divides its outer header levels (`div-level`; by default all but the innermost)
///   with a line at each group's start and on both table edges, unless its `table-div` is hidden.
/// - A shelf of several axes and no headers divides the axes the same way, by default too, unless
///   its divider is hidden or its `div-level` is 0 (seattle, lod; 7 hidden on drill and hr).
/// - A text table (no axis on either shelf) whose rows divide no level still has its top and
///   bottom edges ruled, where there is a column header area above the panes.
/// - A `header-div` the worksheet turns on rules the edge between the shelf's headers and the
///   panes: column headers above them (below, under a vertical axis), row headers to their left.
fn dividers(rows: &ShelfPlan, columns: &ShelfPlan) -> Vec<DividerSpec> {
    let color = |line: Option<&LineFormat>| match line {
        Some(LineFormat::Drawn { color, .. }) => color.clone(),
        _ => None,
    };
    let pattern = |line: Option<&LineFormat>| match line {
        Some(LineFormat::Drawn { pattern, .. }) => pattern
            .as_deref()
            .and_then(line_pattern)
            .filter(|p| *p != LinePattern::Solid),
        _ => None,
    };
    let hidden = |shelf: &ShelfPlan| shelf.dividers.pane == Some(LineFormat::Hidden);
    let level = |shelf: &ShelfPlan| {
        if shelf.slots.len() > 1 && shelf.headers.is_empty() {
            return u32::from(shelf.dividers.level != Some(0));
        }
        let n = u32::try_from(shelf.headers.len()).unwrap_or(u32::MAX);
        shelf
            .dividers
            .level
            .map_or(n.saturating_sub(1), |l| l.min(n))
    };
    let text_table = rows.slots.is_empty() && columns.slots.is_empty();
    let column_headers = columns.headers.iter().any(|h| h.visible)
        || (!rows.field_labels_hidden && !rows.headers.is_empty());
    let mut out = Vec::new();
    for (shelf, kind) in [(rows, DividerShelf::Rows), (columns, DividerShelf::Columns)] {
        let level = level(shelf);
        let ruled_table = kind == DividerShelf::Rows && text_table && column_headers;
        let edges = if !hidden(shelf) && (level >= 1 || ruled_table) {
            DividerEdges::Both
        } else {
            DividerEdges::None
        };
        out.push(DividerSpec {
            shelf: kind,
            level: if edges == DividerEdges::None {
                0
            } else {
                level
            },
            edges,
            color: color(shelf.dividers.pane.as_ref()),
            pattern: pattern(shelf.dividers.pane.as_ref()),
        });
    }
    // The header rule of each shelf lies along the other shelf's edge.
    let rule = |shelf: &ShelfPlan| {
        matches!(shelf.dividers.header, Some(LineFormat::Drawn { .. }))
            && shelf.headers.iter().any(|h| h.visible)
    };
    let below = !rows.slots.is_empty() && columns.slots.is_empty();
    let header_edges = [
        (
            0,
            rule(columns),
            if below {
                DividerEdges::End
            } else {
                DividerEdges::Start
            },
            columns,
        ),
        (1, rule(rows), DividerEdges::Start, rows),
    ];
    for (at, ruled, edge, from) in header_edges {
        let Some(divider) = out.get_mut(at).filter(|_| ruled) else {
            continue;
        };
        if divider.edges == DividerEdges::None {
            divider.color = color(from.dividers.header.as_ref());
            divider.pattern = pattern(from.dividers.header.as_ref());
        }
        divider.edges = union(divider.edges, edge);
    }
    out.retain(|d| d.edges != DividerEdges::None || d.level > 0);
    out
}

fn union(a: DividerEdges, b: DividerEdges) -> DividerEdges {
    match (a, b) {
        (DividerEdges::None, x) | (x, DividerEdges::None) => x,
        (x, y) if x == y => x,
        _ => DividerEdges::Both,
    }
}

/// The library's pattern for a line pattern as Tableau writes it (`line-pattern-only`).
fn line_pattern(written: &str) -> Option<LinePattern> {
    match written {
        "solid" => Some(LinePattern::Solid),
        "dashed" => Some(LinePattern::Dashed),
        "dotted" => Some(LinePattern::Dotted),
        _ => None,
    }
}

/// A pattern as Tableau writes it, where the library draws it other than solid.
fn drawn_pattern(written: Option<&str>) -> Option<&'static str> {
    match written.and_then(line_pattern)? {
        LinePattern::Solid => None,
        LinePattern::Dashed => Some("dashed"),
        LinePattern::Dotted => Some("dotted"),
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use serde_json::json;

    use rfm_ir::app::{
        ChartSpec, DividerEdges, DividerShelf, DividerSpec, HeaderSort, HeaderSpec, LayerSpec,
        LinePattern, MarkTextPart, MarkTextStyle, SortAggregate,
    };
    use rfm_ir::semantic::ViewRole;
    use rfm_ir::visual::{
        AxisPlan, AxisRange, AxisScale, AxisSlot, AxisTitle, Direction, Dividers, FieldUse,
        HeaderLevel, LabelPlan, LineFormat, RangeScope, ShelfPlan, TemplatePart, TextStyle,
        TextTemplate,
    };
    use rfm_ir::{Diagnostic, NodeId, NodeKind};

    use super::{Names, Sheet, codes, lower, pie_diameter};
    use crate::{fields::QueryFields, names::Namespace};

    fn field() -> FieldUse {
        FieldUse {
            instance: NodeId::root(NodeKind::new("inst"), "instance"),
            field: NodeId::root(NodeKind::new("fld"), "field"),
            continuous: false,
            role: ViewRole::Dimension,
        }
    }

    fn headers(visible: &[bool]) -> Vec<HeaderLevel> {
        visible
            .iter()
            .map(|&visible| HeaderLevel {
                field: field(),
                visible,
                format: None,
                height: None,
                width: None,
            })
            .collect()
    }

    fn axis() -> Vec<AxisSlot> {
        vec![AxisSlot {
            index: 0,
            axes: vec![AxisPlan {
                field: field(),
                title: AxisTitle {
                    authored: None,
                    default: String::new(),
                    subtitle: None,
                },
                visible: true,
                range: AxisRange::Automatic { include_zero: true },
                range_scope: RangeScope::Shared,
                reversed: false,
                scale: AxisScale::Linear,
                tick_format: None,
                ticks: None,
                lines: rfm_ir::visual::AxisLines::default(),
                size: None,
            }],
            dual: None,
        }]
    }

    fn shelf(headers: Vec<HeaderLevel>, slots: Vec<AxisSlot>, dividers: Dividers) -> ShelfPlan {
        ShelfPlan {
            headers,
            slots,
            dividers,
            ..ShelfPlan::default()
        }
    }

    fn divider(shelf: DividerShelf, level: u32, edges: DividerEdges) -> DividerSpec {
        DividerSpec {
            shelf,
            level,
            edges,
            color: None,
            pattern: None,
        }
    }

    #[test]
    fn chart_lowering_does_not_use_the_blank_shape_flag_for_a_map() {
        use rfm_ir::visual::{MarkType, ShapePlan};
        use rfm_ir::workbook::ShapeFact;

        let raw = rfm_tableau::read(
            Cursor::new(include_bytes!("../tests/golden/golden-orders.twb")),
            "golden-orders.twb",
            &rfm_tableau::Limits::default(),
        )
        .unwrap();
        let mut workbook = rfm_tableau::extract(&raw).unwrap().workbook;
        let model = rfm_resolve::resolve(&workbook).model;
        let mut visual = rfm_visual::plan(&workbook, &model, None);
        let plan = visual
            .worksheets
            .iter_mut()
            .find(|w| w.name == "Sales by Region")
            .unwrap();
        let name = String::from("Custom/nothing.png");
        workbook.shape_facts.push(ShapeFact {
            name: name.clone(),
            blank: Some(true),
        });
        plan.layers[0].mark = MarkType::Shape;
        plan.layers[0].shape = Some(ShapePlan {
            default: Some(name),
            field: None,
            assignments: Vec::new(),
        });
        let fields = QueryFields::build(&model, plan);
        let paint_nothing = |map| {
            let sheet = Sheet {
                model: &model,
                plan,
                fields: &fields,
                query: "sales",
                file: "sheets/Sales",
                legends: &Default::default(),
                palettes: &[],
                workbook: &workbook,
                grain: None,
                measure_members: None,
                order_values: &[],
                parameters: &Default::default(),
                constants: &Default::default(),
                coordinates: None,
                map,
                planned: false,
                lost_lines: &[],
            };
            let mut names = Names {
                values: &mut Namespace::default(),
                files: &mut Namespace::default(),
            };
            lower(&sheet, &mut names).chart.unwrap().layers[0].blank_shape
        };
        assert!(paint_nothing(false));
        // Map preparation strips the shape before lowering. Exercise this guard with the
        // same held Shape card in both paths.
        assert!(!paint_nothing(true));
    }

    #[test]
    fn a_wired_measure_values_fold_must_list_each_saved_member_but_not_its_other_axis() {
        use rfm_ir::app::Construct;
        use rfm_ir::plan::{MeasureValuesMember, ResultSource};
        use rfm_ir::visual::{LayerAxis, ShelfKind};

        let raw = rfm_tableau::read(
            Cursor::new(include_bytes!("../tests/golden/golden-orders.twb")),
            "golden-orders.twb",
            &rfm_tableau::Limits::default(),
        )
        .unwrap();
        let workbook = rfm_tableau::extract(&raw).unwrap().workbook;
        let model = rfm_resolve::resolve(&workbook).model;
        let mut visual = rfm_visual::plan(&workbook, &model, None);
        let plan = visual
            .worksheets
            .iter_mut()
            .find(|w| w.name == "Segment Summary")
            .unwrap();
        let fold = plan.table.measure_fold.clone().unwrap();
        let mut other = plan.table.rows.headers[0].field.clone();
        other.continuous = true;
        other.role = ViewRole::Measure;
        plan.table.rows.slots = axis();
        plan.table.rows.slots[0].axes[0].field = other.clone();
        let mut layer = plan.layers[0].clone();
        layer.index = 1;
        layer.axis = Some(LayerAxis {
            shelf: ShelfKind::Rows,
            slot: 0,
            axis: 0,
        });
        plan.layers.push(layer);
        let members = fold
            .measures
            .iter()
            .map(|m| MeasureValuesMember {
                name: super::tableau_id(&model, m),
                instance: m.instance.clone(),
                label: String::new(),
                source: ResultSource::Measure {
                    name: m.instance.to_string(),
                },
            })
            .collect::<Vec<_>>();
        let fields = QueryFields::build(&model, plan);
        let lower_members = |members: &[MeasureValuesMember]| {
            let sheet = Sheet {
                model: &model,
                plan,
                fields: &fields,
                query: "summary",
                file: "sheets/Summary",
                legends: &Default::default(),
                palettes: &[],
                workbook: &workbook,
                grain: None,
                measure_members: Some(members),
                order_values: &[],
                parameters: &Default::default(),
                constants: &Default::default(),
                coordinates: None,
                map: false,
                planned: false,
                lost_lines: &[],
            };
            let mut names = Names {
                values: &mut Namespace::default(),
                files: &mut Namespace::default(),
            };
            let mut lowering = super::Lowering {
                sheet: &sheet,
                names: &mut names,
                out: super::Lowered::default(),
                measure_values: None,
                line_notes: Vec::new(),
            };
            let spec = lowering.measure_values(&fold);
            (spec, lowering.out.blockers)
        };
        let (spec, blockers) = lower_members(&members);
        assert!(blockers.is_empty(), "{blockers:?}");
        assert_eq!(
            spec.unwrap().members.last().unwrap().instance,
            other.instance
        );
        let (spec, blockers) = lower_members(&members[1..]);
        assert!(spec.is_none());
        assert!(matches!(blockers.as_slice(), [b] if
            b.construct == Construct::MeasureValues && b.detail.contains(&members[0].name)));
    }

    #[test]
    fn drawn_cards_keep_their_own_label_side_and_maps_keep_none() {
        use rfm_ir::visual::{LabelMarks, LabelSide, MarkType};

        let raw = rfm_tableau::read(
            Cursor::new(include_bytes!("../tests/golden/golden-orders.twb")),
            "golden-orders.twb",
            &rfm_tableau::Limits::default(),
        )
        .unwrap();
        let workbook = rfm_tableau::extract(&raw).unwrap().workbook;
        let model = rfm_resolve::resolve(&workbook).model;
        let mut visual = rfm_visual::plan(&workbook, &model, None);
        let plan = visual
            .worksheets
            .iter_mut()
            .find(|w| w.name == "Monthly Sales")
            .unwrap();
        let card = plan.layers[0].clone();
        plan.layers = [
            (0, MarkType::Circle, LabelSide::Center),
            (1, MarkType::Shape, LabelSide::Right),
            (2, MarkType::Circle, LabelSide::Left),
        ]
        .into_iter()
        .map(|(index, mark, side)| {
            let mut card = card.clone();
            card.index = index;
            card.mark = mark;
            card.label.shown = true;
            card.label.side = Some(side);
            card.label.marks = (index == 1).then_some(LabelMarks::LineEnds {
                first: true,
                last: true,
            });
            card
        })
        .collect();
        for cell in &mut plan.table.grid.cells {
            cell.layers = vec![1, 2];
        }
        let fields = QueryFields::build(&model, plan);
        for map in [false, true] {
            let sheet = Sheet {
                model: &model,
                plan,
                fields: &fields,
                query: "monthly",
                file: "sheets/Monthly",
                legends: &Default::default(),
                palettes: &[],
                workbook: &workbook,
                grain: None,
                measure_members: None,
                order_values: &[],
                parameters: &Default::default(),
                constants: &Default::default(),
                coordinates: None,
                map,
                planned: false,
                lost_lines: &[],
            };
            let mut names = Names {
                values: &mut Namespace::default(),
                files: &mut Namespace::default(),
            };
            let lowered = super::lower(&sheet, &mut names);
            let layers = lowered.chart.unwrap().layers;
            assert_eq!(
                layers
                    .iter()
                    .map(|l| (l.plan_layer, l.label_side))
                    .collect::<Vec<_>>(),
                [
                    (1, (!map).then_some(LabelSide::Right)),
                    (2, (!map).then_some(LabelSide::Left)),
                ]
            );
            // A line that is shown stands in the way of a map only: a map cannot say it is missing.
            let lost = [rfm_visual::LostLine {
                detail: "reference line 1 of pane 1 (stdev), which is not planned".to_owned(),
                scale_only: false,
            }];
            // A map comes here without its axes.
            let mut plan = plan.clone();
            let table = &mut plan.table;
            let slots = table.rows.slots.iter_mut().chain(&mut table.columns.slots);
            slots.filter(|_| map).for_each(|slot| slot.axes.clear());
            let sheet = Sheet {
                plan: &plan,
                lost_lines: &lost,
                ..sheet
            };
            let lowered = super::lower(&sheet, &mut names);
            assert_eq!(lowered.chart.is_none(), map);
            assert_eq!(lowered.omissions.is_empty(), map);
        }
    }

    #[test]
    fn a_shelf_divides_all_but_its_innermost_level_by_default() {
        let rows = shelf(headers(&[true, true]), Vec::new(), Dividers::default());
        let columns = shelf(Vec::new(), axis(), Dividers::default());
        assert_eq!(
            super::dividers(&rows, &columns),
            vec![divider(DividerShelf::Rows, 1, DividerEdges::Both)]
        );
        // One level divides nothing beside an axis.
        let rows = shelf(headers(&[true]), Vec::new(), Dividers::default());
        assert_eq!(super::dividers(&rows, &columns), Vec::new());
        // A hidden `table-div` draws nothing.
        let off = Dividers {
            pane: Some(LineFormat::Hidden),
            ..Dividers::default()
        };
        let rows = shelf(headers(&[true, true]), Vec::new(), off);
        assert_eq!(super::dividers(&rows, &columns), Vec::new());
    }

    #[test]
    fn a_shelf_of_several_axes_divides_them_unless_hidden_or_at_level_0() {
        let two = || {
            let mut slots = axis();
            slots.extend(axis().into_iter().map(|s| AxisSlot { index: 1, ..s }));
            slots
        };
        let rows = shelf(headers(&[true]), Vec::new(), Dividers::default());
        let columns = shelf(Vec::new(), two(), Dividers::default());
        assert_eq!(
            super::dividers(&rows, &columns),
            vec![divider(DividerShelf::Columns, 1, DividerEdges::Both)]
        );
        for off in [
            Dividers {
                pane: Some(LineFormat::Hidden),
                ..Dividers::default()
            },
            Dividers {
                level: Some(0),
                ..Dividers::default()
            },
        ] {
            let columns = shelf(Vec::new(), two(), off);
            assert_eq!(super::dividers(&rows, &columns), Vec::new());
        }
    }

    #[test]
    fn a_set_level_counts_hidden_headers_and_takes_the_shelfs_colour_and_pattern() {
        let columns = shelf(
            headers(&[false, true, true]),
            axis(),
            Dividers {
                pane: Some(LineFormat::Drawn {
                    color: Some("#e6e6e6".to_owned()),
                    pattern: Some("dashed".to_owned()),
                    width: None,
                }),
                level: Some(2),
                ..Dividers::default()
            },
        );
        let rows = shelf(Vec::new(), axis(), Dividers::default());
        assert_eq!(
            super::dividers(&rows, &columns),
            vec![DividerSpec {
                color: Some("#e6e6e6".to_owned()),
                pattern: Some(LinePattern::Dashed),
                ..divider(DividerShelf::Columns, 2, DividerEdges::Both)
            }]
        );
    }

    #[test]
    fn a_text_table_rules_its_top_and_bottom_under_column_headers() {
        let rows = shelf(headers(&[true]), Vec::new(), Dividers::default());
        let columns = shelf(headers(&[true]), Vec::new(), Dividers::default());
        assert_eq!(
            super::dividers(&rows, &columns),
            vec![divider(DividerShelf::Rows, 0, DividerEdges::Both)]
        );
        // No column header area: no field labels over the row headers and no column headers.
        let bare = ShelfPlan {
            field_labels_hidden: true,
            ..rows.clone()
        };
        assert_eq!(super::dividers(&bare, &ShelfPlan::default()), Vec::new());
    }

    #[test]
    fn a_header_rule_lies_along_the_other_shelfs_edge() {
        let on = Dividers {
            header: Some(LineFormat::Drawn {
                color: None,
                pattern: None,
                width: None,
            }),
            ..Dividers::default()
        };
        // Column headers above the panes: the top edge.
        let rows = shelf(Vec::new(), axis(), Dividers::default());
        let columns = shelf(headers(&[true]), axis(), on.clone());
        assert_eq!(
            super::dividers(&rows, &columns),
            vec![divider(DividerShelf::Rows, 0, DividerEdges::Start)]
        );
        // Under a vertical axis, column headers lie below the panes.
        let columns = shelf(headers(&[true]), Vec::new(), on.clone());
        assert_eq!(
            super::dividers(&rows, &columns),
            vec![divider(DividerShelf::Rows, 0, DividerEdges::End)]
        );
        // Hidden headers draw no rule.
        let columns = shelf(headers(&[false]), axis(), on);
        assert_eq!(super::dividers(&rows, &columns), Vec::new());
    }

    fn colored(color: &str) -> TextStyle {
        TextStyle {
            color: Some(color.to_owned()),
            ..TextStyle::default()
        }
    }

    #[test]
    fn a_label_takes_its_templates_colour_before_the_worksheets() {
        let label = |parts: Vec<TemplatePart>| LabelPlan {
            shown: true,
            template: Some(TextTemplate { parts }),
            color: Some("#112233".to_owned()),
            style: None,
            marks: None,
            side: None,
        };
        let text = |t: &str, style| TemplatePart::Text {
            text: t.to_owned(),
            style,
        };
        // Tableau's label editor writes a colour on every run; the label is drawn in it.
        assert_eq!(
            super::label_color(
                &label(vec![
                    text("a", TextStyle::default()),
                    text("b", colored("#333333"))
                ]),
                None
            )
            .as_deref(),
            Some("#333333")
        );
        assert_eq!(
            super::label_color(&label(vec![text("a", TextStyle::default())]), None).as_deref(),
            Some("#112233")
        );
        assert_eq!(
            super::label_color(&label(vec![text("a", colored("#33333300"))]), None),
            None
        );
    }

    fn lowered_label(formats: &str, runs: &str) -> (LayerSpec, Vec<Diagnostic>) {
        let style = if formats.is_empty() {
            String::new()
        } else {
            format!("<style><style-rule element='datalabel'>{formats}</style-rule></style>")
        };
        let xml = format!(
            "<workbook version='18.1'><datasources/><worksheets><worksheet name='Signal Card'>\
                <table><view/>{style}<panes><pane><mark class='Text'/>\
                    <customized-label><formatted-text>{runs}</formatted-text></customized-label>\
                </pane></panes><rows/><cols/></table>\
            </worksheet></worksheets><dashboards><dashboard name='Signal Board'><zones>\
                <zone id='1' type-v2='layout-basic'><zone id='2' name='Signal Card'/></zone>\
            </zones></dashboard></dashboards></workbook>"
        );
        let raw = rfm_tableau::read(
            Cursor::new(xml),
            "signal.twb",
            &rfm_tableau::Limits::default(),
        )
        .unwrap();
        let workbook = rfm_tableau::extract(&raw).unwrap().workbook;
        let model = rfm_resolve::resolve(&workbook).model;
        let plans = rfm_visual::plan(&workbook, &model, None);
        let sheet = Sheet {
            model: &model,
            plan: &plans.worksheets[0],
            fields: &QueryFields::default(),
            query: "signal",
            file: "sheets/Signal",
            legends: &Default::default(),
            palettes: &[],
            workbook: &workbook,
            grain: None,
            measure_members: None,
            order_values: &[],
            parameters: &Default::default(),
            constants: &Default::default(),
            coordinates: None,
            map: false,
            planned: false,
            lost_lines: &[],
        };
        let out = lower(
            &sheet,
            &mut Names {
                values: &mut Namespace::default(),
                files: &mut Namespace::default(),
            },
        );
        (out.chart.expect("drawn").layers.remove(0), out.diagnostics)
    }

    const UNIFORM_LABEL_RUNS: &str = "\
        <run bold='true' fontsize='14'>Crates</run>\
        <run fontsize='19'> </run>\
        <run bold='true' fontsize='14'>packed</run>";

    #[test]
    fn a_uniform_label_supplies_its_own_base_font() {
        let (label, diagnostics) = lowered_label("", UNIFORM_LABEL_RUNS);
        assert_eq!(label.label_bold, Some(true));
        assert_eq!(label.label_font_size, Some(14.0));
        assert_eq!(
            label.label_text,
            Some(vec![MarkTextPart::text("Crates packed")])
        );
        assert!(
            !diagnostics
                .iter()
                .any(|d| d.code == codes::TEMPLATE_REDUCED)
        );
    }

    #[test]
    fn a_uniform_label_overrides_only_the_base_attributes_its_runs_set() {
        let (label, _) = lowered_label(
            "<format attr='font-size' value='11'/><format attr='font-family' value='Verdana'/>",
            UNIFORM_LABEL_RUNS,
        );
        assert_eq!(label.label_bold, Some(true));
        assert_eq!(label.label_font_size, Some(14.0));
        assert_eq!(label.label_font_family.as_deref(), Some("Verdana"));
        assert_eq!(
            label.label_text,
            Some(vec![MarkTextPart::text("Crates packed")])
        );
    }

    #[test]
    fn a_mixed_label_keeps_the_style_overrides_on_its_parts() {
        let (label, _) = lowered_label(
            "<format attr='font-size' value='11'/>",
            "<run bold='true' fontsize='14'>Crates</run><run fontcolor='#287758'> packed</run>",
        );
        assert_eq!(label.label_font_size, Some(11.0));
        assert_eq!(
            label.label_text,
            Some(vec![
                MarkTextPart::Text {
                    text: "Crates".to_owned(),
                    style: Some(MarkTextStyle {
                        bold: Some(true),
                        font_size: Some(14.0),
                        ..MarkTextStyle::default()
                    }),
                },
                MarkTextPart::Text {
                    text: " packed".to_owned(),
                    style: Some(MarkTextStyle {
                        color: Some("#287758".to_owned()),
                        ..MarkTextStyle::default()
                    }),
                },
            ])
        );
    }

    #[test]
    fn a_uniform_label_reports_only_the_italic_and_underline_it_drops() {
        let (label, diagnostics) = lowered_label(
            "",
            "<run fontsize='14' italic='true' underline='true'>Crates packed</run>",
        );
        assert_eq!(label.label_font_size, Some(14.0));
        let omitted: Vec<_> = diagnostics
            .iter()
            .filter(|d| d.code == codes::TEMPLATE_REDUCED)
            .map(|d| d.message.as_str())
            .collect();
        assert_eq!(
            omitted,
            [
                "the label text of layer 0 is drawn without italic",
                "the label text of layer 0 is drawn without underline",
            ],
        );
    }

    #[test]
    fn a_mixed_label_reports_underline_instead_of_declaring_it() {
        let (label, diagnostics) = lowered_label(
            "",
            "<run bold='true'>Crates</run><run underline='true'> packed</run>",
        );
        assert_eq!(
            label.label_text,
            Some(vec![
                MarkTextPart::Text {
                    text: "Crates".to_owned(),
                    style: Some(MarkTextStyle {
                        bold: Some(true),
                        ..MarkTextStyle::default()
                    }),
                },
                MarkTextPart::text(" packed"),
            ])
        );
        let omitted: Vec<_> = diagnostics
            .iter()
            .filter(|d| d.code == codes::TEMPLATE_REDUCED)
            .map(|d| d.message.as_str())
            .collect();
        assert_eq!(
            omitted,
            ["the label text of layer 0 is drawn without underline"]
        );
    }

    #[test]
    fn a_uniform_label_with_only_a_trailing_break_does_not_report_alignment() {
        let (label, diagnostics) = lowered_label(
            "",
            "<run fontalignment='0'>A</run><run fontalignment='0'>&#10;</run>",
        );
        assert_eq!(label.label_text, Some(vec![MarkTextPart::text("A\n")]));
        assert!(
            !diagnostics
                .iter()
                .any(|d| d.code == codes::TEMPLATE_REDUCED)
        );
    }

    #[test]
    fn a_uniform_label_reports_dropped_alignment_between_visible_lines() {
        let (label, diagnostics) = lowered_label("", "<run fontalignment='0'>A&#10;B</run>");
        assert_eq!(label.label_text, Some(vec![MarkTextPart::text("A\nB")]));
        let omitted: Vec<_> = diagnostics
            .iter()
            .filter(|d| d.code == codes::TEMPLATE_REDUCED)
            .map(|d| d.message.as_str())
            .collect();
        assert_eq!(
            omitted,
            ["the label text of layer 0 is drawn without its line alignment"]
        );
    }

    #[test]
    fn a_mixed_label_run_does_not_restate_the_base_bold() {
        let (label, _) = lowered_label(
            "<format attr='font-weight' value='bold'/>",
            "<run bold='true' fontsize='14'>Crates</run><run bold='false'> packed</run>",
        );
        assert_eq!(label.label_bold, Some(true));
        assert_eq!(
            label.label_text.unwrap()[0],
            MarkTextPart::Text {
                text: "Crates".to_owned(),
                style: Some(MarkTextStyle {
                    font_size: Some(14.0),
                    ..MarkTextStyle::default()
                }),
            },
        );
    }

    #[test]
    fn a_normal_worksheet_label_weight_is_not_restated() {
        let (label, _) = lowered_label(
            "<format attr='font-weight' value='normal'/>",
            "<run>Crates packed</run>",
        );
        assert_eq!(label.label_bold, None);
    }

    const ORDER_COLUMNS: &str = "\
        <column caption='Region' datatype='string' name='[Region]' role='dimension' type='nominal'/>\
        <column caption='Segment' datatype='string' name='[Segment]' role='dimension' type='nominal'/>\
        <column caption='Tier' datatype='string' name='[Tier]' role='dimension' type='nominal'><aliases>\
            <alias key='&quot;1&quot;' value='Gold'/><alias key='&quot;2&quot;' value='Bronze'/></aliases></column>\
        <column aggregation='Sum' caption='Sales' datatype='real' name='[Sales]' role='measure' type='quantitative'/>\
        <column aggregation='Sum' caption='Profit' datatype='real' name='[Profit]' role='measure' type='quantitative'/>";

    const ORDER_INSTANCES: &str = "\
        <column-instance column='[Region]' derivation='None' name='[none:Region:nk]' pivot='key' type='nominal'/>\
        <column-instance column='[Segment]' derivation='None' name='[none:Segment:nk]' pivot='key' type='nominal'/>\
        <column-instance column='[Tier]' derivation='None' name='[none:Tier:nk]' pivot='key' type='nominal'/>\
        <column-instance column='[Sales]' derivation='Sum' name='[sum:Sales:qk]' pivot='key' type='quantitative'/>\
        <column-instance column='[Sales]' derivation='Avg' name='[avg:Sales:qk]' pivot='key' type='quantitative'/>\
        <column-instance column='[Sales]' derivation='Max' name='[max:Sales:qk]' pivot='key' type='quantitative'/>\
        <column-instance column='[Profit]' derivation='Sum' name='[sum:Profit:qk]' pivot='key' type='quantitative'/>\
        <column-instance column='[Profit]' derivation='None' name='[none:Profit:ok]' pivot='key' type='ordinal'/>";

    /// The headers of a bar chart of `cols` by `rows` with the sorts `view`, the key of each query
    /// field by its column-instance name, and the diagnostics.
    fn sorted_headers(
        rows: &str,
        cols: &str,
        view: &str,
    ) -> (Vec<HeaderSpec>, Vec<(String, String)>, Vec<Diagnostic>) {
        sorted_headers_on("", rows, cols, view)
    }

    /// [`sorted_headers`] with the data source's `<connection>` element `connection`.
    fn sorted_headers_on(
        connection: &str,
        rows: &str,
        cols: &str,
        view: &str,
    ) -> (Vec<HeaderSpec>, Vec<(String, String)>, Vec<Diagnostic>) {
        let (chart, keys, diagnostics) =
            lowered_on(connection, rows, cols, view, "<mark class='Bar'/>");
        (chart.headers, keys, diagnostics)
    }

    /// The chart of `cols` by `rows` with `view` and the pane `pane`, the key of each query field
    /// by its column-instance name, and the diagnostics.
    fn lowered(
        rows: &str,
        cols: &str,
        view: &str,
        pane: &str,
    ) -> (ChartSpec, Vec<(String, String)>, Vec<Diagnostic>) {
        lowered_on("", rows, cols, view, pane)
    }

    /// [`lowered`] with the data source's `<connection>` element `connection`.
    fn lowered_on(
        connection: &str,
        rows: &str,
        cols: &str,
        view: &str,
        pane: &str,
    ) -> (ChartSpec, Vec<(String, String)>, Vec<Diagnostic>) {
        let xml = format!(
            "<workbook version='18.1'>\
                <datasources><datasource caption='Shop' name='ds'>{connection}{ORDER_COLUMNS}</datasource></datasources>\
                <worksheets><worksheet name='Sorted'><table><view>\
                    <datasources><datasource caption='Shop' name='ds'/></datasources>\
                    <datasource-dependencies datasource='ds'>{ORDER_COLUMNS}{ORDER_INSTANCES}</datasource-dependencies>\
                    {view}</view><panes><pane>{pane}</pane></panes>\
                    <rows>{rows}</rows><cols>{cols}</cols></table></worksheet></worksheets>\
                <dashboards><dashboard name='Board'><zones><zone id='1' type-v2='layout-basic'>\
                    <zone id='2' name='Sorted'/></zone></zones></dashboard></dashboards></workbook>"
        );
        let raw = rfm_tableau::read(
            Cursor::new(xml),
            "sorted.twb",
            &rfm_tableau::Limits::default(),
        )
        .unwrap();
        let workbook = rfm_tableau::extract(&raw).unwrap().workbook;
        let model = rfm_resolve::resolve(&workbook).model;
        let plans = rfm_visual::plan(&workbook, &model, None);
        let mut fields = QueryFields::build(&model, &plans.worksheets[0]);
        fields.add_column_formats(&model, &workbook, &plans.worksheets[0].id);
        let keys = fields
            .as_slice()
            .iter()
            .map(|f| (f.instance.as_str().to_owned(), f.key.clone()))
            .collect();
        let sheet = Sheet {
            model: &model,
            plan: &plans.worksheets[0],
            fields: &fields,
            query: "sorted",
            file: "sheets/Sorted",
            legends: &Default::default(),
            palettes: &[],
            workbook: &workbook,
            grain: None,
            measure_members: None,
            order_values: &[],
            parameters: &Default::default(),
            constants: &Default::default(),
            coordinates: None,
            map: false,
            planned: false,
            lost_lines: &[],
        };
        let out = lower(
            &sheet,
            &mut Names {
                values: &mut Namespace::default(),
                files: &mut Namespace::default(),
            },
        );
        (out.chart.expect("drawn"), keys, out.diagnostics)
    }

    /// A pie sized by a field in each cell of a header takes the mark size as its largest pie's
    /// share of the band; in a single pane it keeps the library's size range, and says so.
    #[test]
    fn a_sized_pie_in_a_headers_cells_takes_the_mark_size_as_its_largest_share() {
        let pane = "<mark class='Pie'/><encodings><color column='[ds].[none:Segment:nk]'/>\
            <size column='[ds].[sum:Sales:qk]'/></encodings>\
            <style><style-rule element='mark'><format attr='size' value='1.5'/></style-rule></style>";
        let setting = |d: &[Diagnostic]| d.iter().any(|d| d.message.contains("the mark size"));
        let (chart, _, diagnostics) = lowered("[ds].[none:Region:nk]", "", "", pane);
        assert_eq!(chart.layers[0].band, Some(pie_diameter(1.5)));
        assert!(!setting(&diagnostics), "{diagnostics:?}");
        let (chart, _, diagnostics) = lowered("", "", "", pane);
        assert_eq!(chart.layers[0].band, None);
        assert!(setting(&diagnostics), "{diagnostics:?}");
    }

    fn key_of(keys: &[(String, String)], instance: &str) -> String {
        keys.iter()
            .find(|(i, _)| i.contains(instance))
            .map(|(_, k)| k.clone())
            .expect("a query field")
    }

    fn refused(diagnostics: &[Diagnostic]) -> bool {
        diagnostics
            .iter()
            .any(|d| d.code == codes::ORDER_VALUE_PER_MEMBER)
    }

    #[test]
    fn a_header_sorted_by_a_field_of_its_own_rows_orders_by_its_value() {
        let (headers, keys, diagnostics) = sorted_headers(
            "[ds].[none:Region:nk]",
            "[ds].[avg:Sales:qk]",
            "<computed-sort column='[ds].[none:Region:nk]' direction='DESC' using='[ds].[avg:Sales:qk]'/>",
        );
        // One row per member: any aggregate is its own value.
        assert_eq!(
            headers.first().and_then(|h| h.sort.clone()),
            Some(HeaderSort::Field {
                field: key_of(&keys, "avg:Sales"),
                aggregate: None,
                direction: Direction::Descending,
                nested: false,
                ties: None,
            })
        );
        assert_eq!(headers[0].order, None);
        assert!(!refused(&diagnostics));
    }

    #[test]
    fn a_descending_toolbar_sort_orders_equal_values_descending() {
        let sort = |direction: &str| {
            format!(
                "<shelf-sorts><shelf-sort-v2 dimension-to-sort='[ds].[none:Region:nk]' direction='{direction}' is-on-innermost-dimension='true' measure-to-sort-by='[ds].[sum:Sales:qk]' shelf='rows'/></shelf-sorts>"
            )
        };
        let ties = |direction: &str| {
            let (headers, _, _) = sorted_headers(
                "[ds].[none:Region:nk]",
                "[ds].[sum:Sales:qk]",
                &sort(direction),
            );
            match headers.first().and_then(|h| h.sort.clone()) {
                Some(HeaderSort::Field { ties, .. }) => ties,
                other => panic!("{other:?}"),
            }
        };
        assert_eq!(ties("DESC"), Some(Direction::Descending));
        assert_eq!(ties("ASC"), None);
    }

    #[test]
    fn finer_rows_combine_a_sum_or_a_maximum_and_never_an_average() {
        let rows = "([ds].[none:Region:nk] / [ds].[none:Segment:nk])";
        let sort = |using: &str| {
            format!(
                "<computed-sort column='[ds].[none:Region:nk]' direction='ASC' using='[ds].[{using}:Sales:qk]'/>"
            )
        };
        let (headers, keys, _) = sorted_headers(rows, "[ds].[sum:Sales:qk]", &sort("sum"));
        assert_eq!(
            headers.first().and_then(|h| h.sort.clone()),
            Some(HeaderSort::Field {
                field: key_of(&keys, "sum:Sales"),
                aggregate: None,
                direction: Direction::Ascending,
                nested: false,
                ties: None,
            })
        );
        let (headers, keys, _) = sorted_headers(rows, "[ds].[max:Sales:qk]", &sort("max"));
        assert_eq!(
            headers.first().and_then(|h| h.sort.clone()),
            Some(HeaderSort::Field {
                field: key_of(&keys, "max:Sales"),
                aggregate: Some(SortAggregate::Max),
                direction: Direction::Ascending,
                nested: false,
                ties: None,
            })
        );
        let (headers, _, diagnostics) = sorted_headers(rows, "[ds].[avg:Sales:qk]", &sort("avg"));
        assert_eq!(headers, Vec::new());
        assert!(refused(&diagnostics));
    }

    #[test]
    fn a_sort_by_a_field_the_query_does_not_return_is_a_note() {
        let (headers, _, diagnostics) = sorted_headers(
            "[ds].[none:Region:nk]",
            "[ds].[sum:Sales:qk]",
            "<computed-sort column='[ds].[none:Region:nk]' direction='DESC' using='[ds].[sum:Profit:qk]'/>",
        );
        assert_eq!(headers.first().and_then(|h| h.sort.clone()), None);
        assert!(refused(&diagnostics));
        assert!(!diagnostics.iter().any(|d| d.code == codes::ORDER_FROM_DATA));
    }

    #[test]
    fn an_alphabetic_header_is_ordered_by_its_members() {
        let (headers, _, diagnostics) = sorted_headers(
            "[ds].[none:Region:nk]",
            "[ds].[sum:Sales:qk]",
            "<alphabetic-sort column='[ds].[none:Region:nk]' direction='DESC'/>",
        );
        assert_eq!(
            headers.first().and_then(|h| h.sort.clone()),
            Some(HeaderSort::Member {
                direction: Direction::Descending
            })
        );
        assert!(!refused(&diagnostics));
    }

    #[test]
    fn a_number_in_the_data_sources_order_is_drawn_ascending() {
        let (headers, _, _) = sorted_headers("[ds].[none:Profit:ok]", "[ds].[sum:Sales:qk]", "");
        assert_eq!(
            headers.first().and_then(|h| h.sort.clone()),
            Some(HeaderSort::Member {
                direction: Direction::Ascending
            })
        );
        // Text keeps the rows' order.
        let (headers, _, _) = sorted_headers("[ds].[none:Region:nk]", "[ds].[sum:Sales:qk]", "");
        assert_eq!(headers, Vec::new());
        // Text with aliases read through the older Excel connector is drawn in its aliases' order,
        // which the library sorts by; through a newer connector it keeps the rows' order.
        let tier = |connection: &str| {
            let (headers, _, _) =
                sorted_headers_on(connection, "[ds].[none:Tier:nk]", "[ds].[sum:Sales:qk]", "");
            headers.first().and_then(|h| h.sort.clone())
        };
        let by_alias = Some(HeaderSort::Member {
            direction: Direction::Ascending,
        });
        assert_eq!(
            tier("<connection class='excel' filename='a.xls'/>"),
            by_alias
        );
        assert_eq!(
            tier(
                "<connection class='federated'><named-connections>\
                    <named-connection caption='a' name='excel.1'><connection class='excel' filename='a.xls'/>\
                    </named-connection></named-connections></connection>"
            ),
            by_alias
        );
        assert_eq!(tier(""), None);
        assert_eq!(
            tier(
                "<connection class='federated'><named-connections>\
                    <named-connection caption='a' name='excel-direct.1'><connection class='excel-direct' filename='a.xlsx'/>\
                    </named-connection></named-connections></connection>"
            ),
            None
        );
    }

    #[test]
    fn a_manual_order_places_the_members_it_leaves_out_where_it_says() {
        let manual = |direction: &str, buckets: &[&str]| {
            let buckets: String = buckets
                .iter()
                .map(|b| format!("<bucket>{b}</bucket>"))
                .collect();
            let (headers, _, diagnostics) = sorted_headers(
                "[ds].[none:Region:nk]",
                "[ds].[sum:Sales:qk]",
                &format!(
                    "<manual-sort column='[ds].[none:Region:nk]' direction='{direction}'><dictionary>{buckets}</dictionary></manual-sort>"
                ),
            );
            assert!(!diagnostics.iter().any(|d| d.code == codes::MEMBER_LITERAL));
            let header = headers.into_iter().next().expect("a header");
            (header.order, header.order_last)
        };
        let (east, west) = (json!("East"), json!("West"));
        let middle = ["&quot;East&quot;", "%all%", "&quot;West&quot;"];
        assert_eq!(
            manual("ASC", &middle),
            (Some(vec![east.clone()]), Some(vec![west.clone()]))
        );
        assert_eq!(
            manual("DESC", &middle),
            (Some(vec![west.clone()]), Some(vec![east.clone()]))
        );
        assert_eq!(
            manual("ASC", &["%all%", "&quot;West&quot;"]),
            (None, Some(vec![west.clone()]))
        );
        assert_eq!(
            manual("ASC", &["&quot;East&quot;", "&quot;West&quot;", "%all%"]),
            (Some(vec![east, west]), None)
        );
    }

    #[test]
    fn a_header_sorted_by_itself_is_drawn_by_its_members_in_that_direction() {
        for (written, direction) in [
            ("ASC", Direction::Ascending),
            ("DESC", Direction::Descending),
        ] {
            let (headers, _, diagnostics) = sorted_headers(
                "[ds].[none:Region:nk]",
                "[ds].[sum:Sales:qk]",
                &format!(
                    "<computed-sort column='[ds].[none:Region:nk]' direction='{written}' using='[ds].[none:Region:nk]'/>"
                ),
            );
            assert_eq!(
                headers.first().and_then(|h| h.sort.clone()),
                Some(HeaderSort::Member { direction })
            );
            assert!(!refused(&diagnostics));
            assert!(!diagnostics.iter().any(|d| d.code == codes::ORDER_FROM_DATA));
        }
    }
}
