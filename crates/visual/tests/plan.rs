//! The planner on small synthetic workbooks: the table structure, layers and their channels,
//! mark types (from the workbook, from a report and by each step of the inference rule),
//! stacking, member orders, axes, reference lines, text templates and colour assignments.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test helpers may panic"
)]

use std::io::Cursor;

use rfm_ir::oracle::OracleCapture;
use rfm_ir::semantic::{SemanticModel, ViewRole};
use rfm_ir::visual::{
    AxisRange, AxisScale, Channel, ColorScheme, Direction, DisagreementKind, Dividers, Feature,
    FieldUse, Layer, LayerAxis, LineFormat, MarkSource, MarkType, OrderSource, Ordering,
    RangeScope, ReferenceAggregate, ReferenceScope, ReferenceValue, ShelfKind, StackingSource,
    TemplatePart, VisualPlans, WorksheetPlan,
};
use rfm_ir::{NodeId, Severity, SupportLevel};
use rfm_tableau::{Limits, extract, read};
use rfm_visual::{codes, compare, plan};
use serde_json::json;

const REGION: &str = "[ds].[none:Region:nk]";
const SEGMENT: &str = "[ds].[none:Segment:nk]";
const SALES: &str = "[ds].[sum:Sales:qk]";
const PROFIT: &str = "[ds].[sum:Profit:qk]";
const AVG_SALES: &str = "[ds].[avg:Sales:qk]";
const YEAR: &str = "[ds].[yr:Order Date:ok]";
const MONTH: &str = "[ds].[tmn:Order Date:qk]";
const MONTH_PART: &str = "[ds].[mn:Order Date:qk]";
const NAMES: &str = "[ds].[:Measure Names]";
const VALUES: &str = "[ds].[Multiple Values]";
const LATITUDE: &str = "[ds].[Latitude (generated)]";
const LONGITUDE: &str = "[ds].[Longitude (generated)]";

const COLUMNS: &str = "\
<column caption='Region' datatype='string' name='[Region]' role='dimension' type='nominal'/>\
<column caption='Segment' datatype='string' name='[Segment]' role='dimension' type='nominal'/>\
<column aggregation='Sum' caption='Sales' datatype='real' name='[Sales]' role='measure' type='quantitative'/>\
<column aggregation='Sum' caption='Profit' datatype='real' name='[Profit]' role='measure' type='quantitative'/>\
<column caption='Order Date' datatype='date' name='[Order Date]' role='dimension' type='ordinal'/>";

const INSTANCES: &str = "\
<column-instance column='[Region]' derivation='None' name='[none:Region:nk]' pivot='key' type='nominal'/>\
<column-instance column='[Segment]' derivation='None' name='[none:Segment:nk]' pivot='key' type='nominal'/>\
<column-instance column='[Sales]' derivation='Sum' name='[sum:Sales:qk]' pivot='key' type='quantitative'/>\
<column-instance column='[Sales]' derivation='Avg' name='[avg:Sales:qk]' pivot='key' type='quantitative'/>\
<column-instance column='[Profit]' derivation='Sum' name='[sum:Profit:qk]' pivot='key' type='quantitative'/>\
<column-instance column='[Order Date]' derivation='Year' name='[yr:Order Date:ok]' pivot='key' type='ordinal'/>\
<column-instance column='[Order Date]' derivation='Month-Trunc' name='[tmn:Order Date:qk]' pivot='key' type='quantitative'/>\
<column-instance column='[Order Date]' derivation='Month' name='[mn:Order Date:qk]' pivot='key' type='quantitative'/>";

/// One worksheet of a synthetic workbook; empty parts are left out.
#[derive(Default)]
struct Sheet<'a> {
    /// Elements of the view after the data source dependencies (filters, sorts).
    view: &'a str,
    /// Style rules of the worksheet.
    style: &'a str,
    /// The panes; one automatic pane when empty.
    panes: &'a str,
    rows: &'a str,
    cols: &'a str,
    /// Style rules of the data source.
    datasource_style: &'a str,
}

impl Sheet<'_> {
    fn xml(&self) -> String {
        let panes = if self.panes.is_empty() {
            "<pane><mark class='Automatic'/></pane>"
        } else {
            self.panes
        };
        let style = |rules: &str| {
            if rules.is_empty() {
                String::new()
            } else {
                format!("<style>{rules}</style>")
            }
        };
        format!(
            "<?xml version='1.0' encoding='utf-8' ?>\n\
             <workbook version='18.1' xmlns:user='http://www.tableausoftware.com/xml/user'>\
             <datasources><datasource caption='Synthetic' name='ds'>{COLUMNS}{ds_style}</datasource></datasources>\
             <worksheets><worksheet name='Sheet 1'><table><view>\
             <datasources><datasource caption='Synthetic' name='ds'/></datasources>\
             <datasource-dependencies datasource='ds'>{COLUMNS}{INSTANCES}</datasource-dependencies>\
             {view}</view>{style}<panes>{panes}</panes>\
             <rows>{rows}</rows><cols>{cols}</cols></table></worksheet></worksheets>\
             <dashboards><dashboard name='Dashboard 1'><zones><zone id='1' type-v2='layout-basic'>\
             <zone id='2' name='Sheet 1'/></zone></zones></dashboard></dashboards></workbook>\n",
            ds_style = style(self.datasource_style),
            view = self.view,
            style = style(self.style),
            rows = self.rows,
            cols = self.cols,
        )
    }
}

struct Planned {
    plans: VisualPlans,
    model: SemanticModel,
}

impl Planned {
    fn sheet(&self) -> &WorksheetPlan {
        assert_eq!(
            self.plans.worksheets.len(),
            1,
            "{:#?}",
            self.plans.diagnostics
        );
        &self.plans.worksheets[0]
    }

    fn layer(&self, index: usize) -> &Layer {
        &self.sheet().layers[index]
    }

    /// The column instance a field use names, as `[ds].[instance]`.
    fn name(&self, field: &FieldUse) -> String {
        let instance = self.model.instance(&field.instance).expect("instance");
        assert_eq!(instance.field.as_ref(), Some(&field.field));
        self.instance_name(&field.instance)
    }

    fn instance_name(&self, id: &NodeId) -> String {
        let instance = self.model.instance(id).expect("instance");
        format!("[{}].{}", instance.datasource, instance.name)
    }

    fn detail(&self, layer: usize) -> Vec<String> {
        let mut names: Vec<String> = self
            .layer(layer)
            .detail
            .iter()
            .map(|i| self.instance_name(i))
            .collect();
        names.sort_unstable();
        names
    }

    fn names<'a>(&self, fields: impl IntoIterator<Item = &'a FieldUse>) -> Vec<String> {
        fields.into_iter().map(|f| self.name(f)).collect()
    }

    fn channel(&self, layer: usize, channel: Channel) -> Vec<String> {
        self.names(
            self.layer(layer)
                .channels
                .iter()
                .filter(|c| c.channel == channel)
                .map(|c| &c.field),
        )
    }

    fn has(&self, code: &rfm_ir::DiagnosticCode) -> bool {
        self.plans.diagnostics.iter().any(|d| d.code == *code)
    }
}

fn plan_sheet(sheet: &Sheet<'_>, capture: Option<&OracleCapture>) -> Planned {
    plan_xml(&sheet.xml(), capture)
}

fn plan_xml(xml: &str, capture: Option<&OracleCapture>) -> Planned {
    let raw = read(Cursor::new(xml.as_bytes()), "Book.twb", &Limits::default()).unwrap();
    let workbook = extract(&raw).unwrap().workbook;
    let model = rfm_resolve::resolve(&workbook).model;
    let plans = plan(&workbook, &model, capture);
    let again = plan(&workbook, &model, capture);
    assert_eq!(
        serde_json::to_string(&plans).unwrap(),
        serde_json::to_string(&again).unwrap()
    );
    Planned { plans, model }
}

fn automatic(rows: &str, cols: &str) -> Planned {
    plan_sheet(
        &Sheet {
            rows,
            cols,
            ..Sheet::default()
        },
        None,
    )
}

/// A field as the report names it; the synthetic workbook's `:qk` instances are continuous.
fn spec_field(reference: &str) -> serde_json::Value {
    let column_type = if reference.ends_with(":qk]") {
        "continuous"
    } else {
        "discrete"
    };
    json!({ "name": reference, "fieldId": reference, "columnType": column_type })
}

/// A capture of one worksheet named `Sheet 1` whose report has the given shelves and marks
/// cards (primitive type and `(channel, field)` encodings).
fn capture(rows: &[&str], cols: &[&str], marks: &[(&str, &[(&str, &str)])]) -> OracleCapture {
    let marks: Vec<_> = marks
        .iter()
        .map(|(primitive, encodings)| {
            let encodings: Vec<_> = encodings
                .iter()
                .map(|(channel, field)| json!({ "channel": channel, "field": spec_field(field) }))
                .collect();
            json!({ "primitiveType": primitive, "encodings": encodings })
        })
        .collect();
    let value = json!({
        "schemaVersion": rfm_ir::oracle::ORACLE_SCHEMA_VERSION,
        "source": {
            "viewUrl": "https://example.invalid/views/Book/Sheet1",
            "workbook": "Book",
            "initialSheet": "Sheet 1",
            "publishedSheets": [],
            "viewport": { "width": 800, "height": 600 }
        },
        "provenance": {
            "capturedAt": "2000-01-01T00:00:00Z",
            "browser": { "name": "synthetic", "version": "0", "userAgent": "synthetic" },
            "harnessVersion": "0",
            "embeddingApi": "0"
        },
        "timings": { "firstInteractiveMs": 0, "loadAttempts": 1, "totalMs": 0 },
        "parameters": [],
        "scenarios": [{
            "id": "default",
            "steps": [],
            "state": { "activeSheet": "Sheet 1", "parameters": [], "selections": [], "filters": [] },
            "sheets": [{
                "name": "Sheet 1",
                "sheetType": "worksheet",
                "worksheets": [{
                    "name": "Sheet 1",
                    "data": { "status": "failed", "reason": "apiError", "message": "not read" },
                    "visualSpecification": {
                        "status": "captured",
                        "rowFields": rows.iter().map(|r| spec_field(r)).collect::<Vec<_>>(),
                        "columnFields": cols.iter().map(|c| spec_field(c)).collect::<Vec<_>>(),
                        "activeMarksIndex": 0,
                        "marks": marks
                    },
                    "timings": { "readMs": 0 }
                }],
                "timings": {}
            }],
            "timings": { "stepsMs": [], "totalMs": 0 }
        }]
    });
    serde_json::from_value(value).expect("synthetic capture")
}

#[test]
fn one_discrete_and_one_continuous_field() {
    let planned = automatic(REGION, SALES);
    let sheet = planned.sheet();
    assert_eq!(sheet.support, SupportLevel::Approximate);
    assert_eq!(
        planned.names(sheet.table.rows.headers.iter().map(|h| &h.field)),
        [REGION]
    );
    assert!(sheet.table.rows.slots.is_empty());
    assert!(sheet.table.columns.headers.is_empty());
    let slots = &sheet.table.columns.slots;
    assert_eq!(slots.len(), 1);
    assert_eq!(slots[0].axes.len(), 1);
    assert!(slots[0].dual.is_none());
    let axis = &slots[0].axes[0];
    assert_eq!(planned.name(&axis.field), SALES);
    assert!(axis.field.continuous);
    assert_eq!(axis.field.role, ViewRole::Measure);
    assert_eq!(axis.title.default, "Sales");
    assert!(axis.title.authored.is_none());
    assert_eq!(axis.range, AxisRange::Automatic { include_zero: true });
    assert_eq!(axis.range_scope, RangeScope::Shared);
    assert_eq!(axis.scale, AxisScale::Linear);
    assert!(axis.visible && !axis.reversed);
    let header = &sheet.table.rows.headers[0].field;
    assert!(!header.continuous);
    assert_eq!(header.role, ViewRole::Dimension);
    assert_eq!((sheet.table.grid.rows, sheet.table.grid.columns), (1, 1));
    assert_eq!(sheet.table.grid.cells[0].layers, [0]);
    let layer = planned.layer(0);
    assert!(layer.axis.is_none());
    assert_eq!(layer.mark, MarkType::Bar);
    assert_eq!(layer.mark_source, MarkSource::Inferred);
    assert_eq!(planned.detail(0), [REGION]);
    assert!(planned.has(&codes::INFERRED_MARK));
}

#[test]
fn grand_totals_and_subtotals_are_left_out_by_name() {
    let rows = format!("({REGION} / {SEGMENT})");
    let xml = Sheet {
        rows: &rows,
        cols: SALES,
        ..Sheet::default()
    }
    .xml();
    assert!(!automatic(&rows, SALES).has(&codes::TOTALS));
    let grand = plan_xml(&xml.replace("<rows>", "<rows total='true'>"), None);
    assert!(grand.has(&codes::TOTALS));
    let subtotals = xml.replace(
        "</cols>",
        &format!("</cols><subtotals><column>{REGION}</column></subtotals>"),
    );
    let planned = plan_xml(&subtotals, None);
    assert!(planned.has(&codes::TOTALS));
    assert!(
        planned
            .sheet()
            .features
            .iter()
            .any(|f| f.feature == Feature::Totals && f.support == SupportLevel::Approximate)
    );
}

#[test]
fn nested_discrete_headers_on_both_shelves() {
    let rows = format!("({REGION} / {SEGMENT})");
    let planned = automatic(&rows, YEAR);
    let sheet = planned.sheet();
    assert_eq!(
        planned.names(sheet.table.rows.headers.iter().map(|h| &h.field)),
        [REGION, SEGMENT]
    );
    assert_eq!(
        planned.names(sheet.table.columns.headers.iter().map(|h| &h.field)),
        [YEAR]
    );
    assert!(sheet.table.rows.slots.is_empty() && sheet.table.columns.slots.is_empty());
    assert_eq!(sheet.table.grid.cells.len(), 1);
    assert_eq!(planned.layer(0).mark, MarkType::Text);
    assert_eq!(planned.layer(0).detail.len(), 3);
}

#[test]
fn two_measures_side_by_side_make_two_panes() {
    let cols = format!("({SALES} + {PROFIT})");
    let panes = format!(
        "<pane><mark class='Automatic'/></pane>\
         <pane id='1' x-axis-name='{SALES}'><mark class='Bar'/></pane>\
         <pane id='2' x-axis-name='{PROFIT}'><mark class='Circle'/></pane>"
    );
    let planned = plan_sheet(
        &Sheet {
            rows: REGION,
            cols: &cols,
            panes: &panes,
            ..Sheet::default()
        },
        None,
    );
    let sheet = planned.sheet();
    let slots = &sheet.table.columns.slots;
    assert_eq!(slots.len(), 2);
    assert!(slots.iter().all(|s| s.axes.len() == 1 && s.dual.is_none()));
    assert_eq!(planned.name(&slots[1].axes[0].field), PROFIT);
    let grid = &sheet.table.grid;
    assert_eq!((grid.rows, grid.columns), (1, 2));
    assert_eq!(grid.cells[0].column_slot, Some(0));
    assert_eq!(grid.cells[0].layers, [1]);
    assert_eq!(grid.cells[1].column_slot, Some(1));
    assert_eq!(grid.cells[1].layers, [2]);
    assert!(planned.layer(0).axis.is_none());
    assert_eq!(
        planned.layer(2).axis,
        Some(LayerAxis {
            shelf: ShelfKind::Columns,
            slot: 1,
            axis: 0
        })
    );
    assert_eq!(planned.layer(1).mark, MarkType::Bar);
    assert_eq!(planned.layer(1).mark_source, MarkSource::Workbook);
    assert_eq!(planned.layer(2).mark, MarkType::Circle);
}

fn dual_axis(synchronized: bool) -> Planned {
    let rows = format!("({SALES} + {PROFIT})");
    let sync = if synchronized {
        " synchronized='true'"
    } else {
        ""
    };
    let style = format!(
        "<style-rule element='axis'>\
         <encoding attr='space' class='0' field='{PROFIT}' field-type='quantitative' fold='true' \
         scope='rows'{sync} type='space'/></style-rule>"
    );
    let panes = format!(
        "<pane><mark class='Automatic'/></pane>\
         <pane id='1' y-axis-name='{SALES}'><mark class='Bar'/></pane>\
         <pane id='2' y-axis-name='{PROFIT}'><mark class='Line'/></pane>"
    );
    plan_sheet(
        &Sheet {
            rows: &rows,
            cols: YEAR,
            style: &style,
            panes: &panes,
            ..Sheet::default()
        },
        None,
    )
}

#[test]
fn a_dual_axis_puts_two_measures_in_one_pane() {
    for synchronized in [true, false] {
        let planned = dual_axis(synchronized);
        let sheet = planned.sheet();
        let slots = &sheet.table.rows.slots;
        assert_eq!(slots.len(), 1, "a dual axis is one slot");
        assert_eq!(
            planned.names(slots[0].axes.iter().map(|a| &a.field)),
            [SALES, PROFIT]
        );
        let dual = slots[0].dual.as_ref().expect("dual axis");
        assert_eq!(dual.synchronized, synchronized);
        assert!(!dual.primary_on_top);
        let grid = &sheet.table.grid;
        assert_eq!((grid.rows, grid.columns), (1, 1));
        assert_eq!(grid.cells[0].layers, [1, 2]);
        assert_eq!(
            planned.layer(2).axis,
            Some(LayerAxis {
                shelf: ShelfKind::Rows,
                slot: 0,
                axis: 1
            })
        );
        assert_eq!(planned.layer(2).mark, MarkType::Line);
    }
}

#[test]
fn measure_names_and_values_fold_the_listed_measures_in_order() {
    let view = format!(
        "<filter class='categorical' column='{NAMES}'>\
         <groupfilter function='union' user:op='manual'>\
         <groupfilter function='member' level='[:Measure Names]' member='&quot;{PROFIT}&quot;'/>\
         <groupfilter function='member' level='[:Measure Names]' member='&quot;{SALES}&quot;'/>\
         </groupfilter></filter>"
    );
    let rows = format!("({REGION} / {NAMES})");
    let panes =
        format!("<pane><mark class='Bar'/><encodings><color column='{NAMES}'/></encodings></pane>");
    let planned = plan_sheet(
        &Sheet {
            view: &view,
            rows: &rows,
            cols: VALUES,
            panes: &panes,
            ..Sheet::default()
        },
        None,
    );
    let sheet = planned.sheet();
    let fold = sheet.table.measure_fold.as_ref().expect("measure fold");
    assert_eq!(planned.names(&fold.measures), [PROFIT, SALES]);
    assert_eq!(planned.name(fold.names.as_ref().unwrap()), NAMES);
    assert_eq!(planned.name(fold.values.as_ref().unwrap()), VALUES);
    let axis = &sheet.table.columns.slots[0].axes[0];
    assert_eq!(axis.title.default, "Value");
    assert!(axis.field.continuous);
    assert_eq!(planned.channel(0, Channel::Color), [NAMES]);
    assert!(
        planned
            .layer(0)
            .detail
            .iter()
            .any(|i| planned.instance_name(i) == NAMES)
    );
}

#[test]
fn a_manual_sort_of_measure_names_orders_the_listed_measures() {
    // Tableau draws the members in the sort's order, not the filter's; the members the sort does
    // not list follow in the filter's order.
    let view = format!(
        "<filter class='categorical' column='{NAMES}'>\
         <groupfilter function='union' user:op='manual'>\
         <groupfilter function='member' level='[:Measure Names]' member='&quot;{PROFIT}&quot;'/>\
         <groupfilter function='member' level='[:Measure Names]' member='&quot;{AVG_SALES}&quot;'/>\
         <groupfilter function='member' level='[:Measure Names]' member='&quot;{SALES}&quot;'/>\
         </groupfilter></filter>\
         <manual-sort column='{NAMES}' direction='ASC'><dictionary>\
         <bucket>&quot;{SALES}&quot;</bucket><bucket>&quot;{PROFIT}&quot;</bucket>\
         </dictionary></manual-sort>"
    );
    let rows = format!("({REGION} / {NAMES})");
    let planned = plan_sheet(
        &Sheet {
            view: &view,
            rows: &rows,
            cols: VALUES,
            ..Sheet::default()
        },
        None,
    );
    let fold = planned.sheet().table.measure_fold.as_ref().unwrap();
    assert_eq!(planned.names(&fold.measures), [SALES, PROFIT, AVG_SALES]);
}

#[test]
fn measure_values_without_a_filter_that_lists_its_measures_is_reported() {
    let rows = format!("({REGION} / {NAMES})");
    let planned = plan_sheet(
        &Sheet {
            rows: &rows,
            cols: VALUES,
            ..Sheet::default()
        },
        None,
    );
    let fold = planned.sheet().table.measure_fold.as_ref().unwrap();
    assert!(fold.measures.is_empty());
    assert!(
        planned
            .plans
            .diagnostics
            .iter()
            .any(|d| d.code == codes::MEASURE_FOLD_MEMBERS)
    );
}

#[test]
fn every_mark_class_maps_to_its_mark_type() {
    let cases = [
        ("Bar", MarkType::Bar),
        ("Line", MarkType::Line),
        ("Area", MarkType::Area),
        ("Square", MarkType::Square),
        ("Circle", MarkType::Circle),
        ("Shape", MarkType::Shape),
        ("Text", MarkType::Text),
        ("Pie", MarkType::Pie),
        ("GanttBar", MarkType::Gantt),
        ("Multipolygon", MarkType::FilledMap),
        ("Polygon", MarkType::Polygon),
        ("Density", MarkType::Density),
    ];
    for (class, mark) in cases {
        let panes = format!("<pane><mark class='{class}'/></pane>");
        let planned = plan_sheet(
            &Sheet {
                rows: REGION,
                cols: SALES,
                panes: &panes,
                ..Sheet::default()
            },
            None,
        );
        let layer = planned.layer(0);
        assert_eq!(layer.mark, mark, "{class}");
        assert_eq!(layer.mark_source, MarkSource::Workbook);
        assert!(layer.inferred_mark.is_none());
        let unplanned = mark == MarkType::Density;
        let map = mark == MarkType::FilledMap;
        assert_eq!(
            planned.sheet().support == SupportLevel::Unsupported,
            unplanned || map,
            "{class}"
        );
        assert_eq!(planned.has(&codes::UNSUPPORTED_MARK), unplanned, "{class}");
        assert_eq!(planned.has(&codes::MAP), map, "{class}");
    }
}

#[test]
fn every_channel_is_bound_with_its_role_and_continuity() {
    let panes = format!(
        "<pane><mark class='Circle'/><encodings>\
         <color column='{SEGMENT}'/><size column='{PROFIT}'/><shape column='{SEGMENT}'/>\
         <text column='{SALES}'/><lod column='{YEAR}'/><tooltip column='{AVG_SALES}'/>\
         <path column='{MONTH}'/><wedge-size column='{PROFIT}'/>\
         </encodings></pane>"
    );
    let planned = plan_sheet(
        &Sheet {
            rows: REGION,
            cols: SALES,
            panes: &panes,
            ..Sheet::default()
        },
        None,
    );
    let expected = [
        (Channel::Color, SEGMENT),
        (Channel::Size, PROFIT),
        (Channel::Shape, SEGMENT),
        (Channel::Label, SALES),
        (Channel::Detail, YEAR),
        (Channel::Tooltip, AVG_SALES),
        (Channel::Path, MONTH),
        (Channel::Angle, PROFIT),
    ];
    let layer = planned.layer(0);
    assert_eq!(layer.channels.len(), expected.len());
    for ((channel, reference), binding) in expected.iter().zip(&layer.channels) {
        assert_eq!(binding.channel, *channel);
        assert_eq!(planned.name(&binding.field), *reference);
    }
    let color = &layer.channels[0].field;
    assert!(!color.continuous);
    assert_eq!(color.role, ViewRole::Dimension);
    let size = &layer.channels[1].field;
    assert!(size.continuous);
    assert_eq!(size.role, ViewRole::Measure);
    let path = &layer.channels[6].field;
    assert!(path.continuous);
    assert_eq!(path.role, ViewRole::Dimension);
}

#[test]
fn detail_fields_split_the_marks() {
    let panes = format!(
        "<pane><mark class='Circle'/><encodings>\
         <lod column='{SEGMENT}'/><color column='{YEAR}'/><size column='{PROFIT}'/>\
         </encodings></pane>"
    );
    let planned = plan_sheet(
        &Sheet {
            rows: REGION,
            cols: SALES,
            panes: &panes,
            ..Sheet::default()
        },
        None,
    );
    let mut expected = vec![REGION, SEGMENT, YEAR];
    expected.sort_unstable();
    assert_eq!(planned.detail(0), expected, "measures never split marks");
}

fn bars(colored: bool, style: &str) -> Planned {
    let encodings = if colored {
        format!("<encodings><color column='{SEGMENT}'/></encodings>")
    } else {
        String::new()
    };
    let panes = format!("<pane><mark class='Bar'/>{encodings}</pane>");
    plan_sheet(
        &Sheet {
            rows: REGION,
            cols: SALES,
            style,
            panes: &panes,
            ..Sheet::default()
        },
        None,
    )
}

#[test]
fn bars_stack_by_rule_and_by_the_workbook() {
    let stacked = bars(true, "");
    assert!(stacked.layer(0).stacking.stacked);
    assert_eq!(stacked.layer(0).stacking.source, StackingSource::Rule);
    let alone = bars(false, "");
    assert!(!alone.layer(0).stacking.stacked);
    assert_eq!(alone.layer(0).stacking.source, StackingSource::Rule);
    let off = bars(
        true,
        "<style-rule element='mark'><format attr='stack-marks' value='off'/></style-rule>",
    );
    assert!(!off.layer(0).stacking.stacked);
    assert_eq!(off.layer(0).stacking.source, StackingSource::Workbook);
    let on = bars(
        false,
        "<style-rule element='mark'><format attr='stack-marks' value='on'/></style-rule>",
    );
    assert!(on.layer(0).stacking.stacked);
    assert_eq!(on.layer(0).stacking.source, StackingSource::Workbook);
}

fn order_of(planned: &Planned, reference: &str) -> (Ordering, OrderSource) {
    let order = planned
        .sheet()
        .orders
        .iter()
        .find(|o| planned.name(&o.field) == reference)
        .expect("an order for every discrete field");
    (order.order.clone(), order.source)
}

#[test]
fn each_sort_kind_orders_members() {
    let rows = format!("({REGION} / {SEGMENT} / {YEAR})");
    let view = format!(
        "<computed-sort column='{REGION}' direction='DESC' using='{SALES}'/>\
         <manual-sort column='{SEGMENT}' direction='ASC'><dictionary>\
         <bucket>&quot;B&quot;</bucket><bucket>&quot;A&quot;</bucket></dictionary></manual-sort>"
    );
    let planned = plan_sheet(
        &Sheet {
            view: &view,
            rows: &rows,
            cols: SALES,
            ..Sheet::default()
        },
        None,
    );
    let (order, source) = order_of(&planned, REGION);
    assert_eq!(source, OrderSource::Worksheet);
    let Ordering::ByField {
        direction,
        using,
        nested,
        toolbar,
    } = order
    else {
        panic!("{order:?}");
    };
    assert_eq!(direction, Direction::Descending);
    assert_eq!(planned.name(&using), SALES);
    assert!(!nested);
    assert!(!toolbar);
    assert_eq!(
        order_of(&planned, SEGMENT),
        (
            Ordering::Manual {
                direction: Direction::Ascending,
                members: vec!["\"B\"".to_owned(), "\"A\"".to_owned()]
            },
            OrderSource::Worksheet
        )
    );
    assert_eq!(
        order_of(&planned, YEAR),
        (
            Ordering::DataSource {
                direction: Direction::Ascending
            },
            OrderSource::Default
        )
    );

    let view = format!(
        "<shelf-sorts><shelf-sort-v2 dimension-to-sort='{REGION}' direction='ASC' \
         is-on-innermost-dimension='true' measure-to-sort-by='{PROFIT}' shelf='rows'/></shelf-sorts>"
    );
    let shelf = plan_sheet(
        &Sheet {
            view: &view,
            rows: REGION,
            cols: SALES,
            ..Sheet::default()
        },
        None,
    );
    let (order, _) = order_of(&shelf, REGION);
    let Ordering::ByField {
        direction,
        using,
        nested,
        toolbar,
    } = order
    else {
        panic!("{order:?}");
    };
    assert_eq!(direction, Direction::Ascending);
    assert_eq!(shelf.name(&using), PROFIT);
    assert!(nested);
    assert!(toolbar);
}

#[test]
fn a_field_sorted_by_itself_is_in_natural_order_with_its_direction() {
    let view = format!("<computed-sort column='{YEAR}' direction='DESC' using='{YEAR}'/>");
    let planned = plan_sheet(
        &Sheet {
            view: &view,
            rows: YEAR,
            cols: SALES,
            ..Sheet::default()
        },
        None,
    );
    assert_eq!(
        order_of(&planned, YEAR),
        (
            Ordering::DataSource {
                direction: Direction::Descending
            },
            OrderSource::Worksheet
        )
    );
}

#[test]
fn a_sort_in_data_source_order_overrides_the_data_source_default() {
    // "Data source order" on the worksheet: the default sort the data source sets for the
    // field no longer applies.
    let defaults = "<default-sorts><manual-sort column='[Region]' direction='ASC'><dictionary>\
                    <bucket>&quot;B&quot;</bucket></dictionary></manual-sort></default-sorts>";
    let planned = |view: &str| {
        let xml = Sheet {
            view,
            rows: REGION,
            cols: SALES,
            ..Sheet::default()
        }
        .xml()
        .replacen(
            &format!("{COLUMNS}</datasource>"),
            &format!("{COLUMNS}{defaults}</datasource>"),
            1,
        );
        assert!(xml.contains(defaults));
        plan_xml(&xml, None)
    };
    let default = planned("");
    assert_eq!(order_of(&default, REGION).1, OrderSource::DataSource);
    let ascending = planned(&format!(
        "<natural-sort column='{REGION}' direction='ASC'/>"
    ));
    assert_eq!(
        order_of(&ascending, REGION),
        (
            Ordering::DataSource {
                direction: Direction::Ascending
            },
            OrderSource::Worksheet
        )
    );
    let descending = planned(&format!(
        "<natural-sort column='{REGION}' direction='DESC'/>"
    ));
    assert_eq!(
        order_of(&descending, REGION),
        (
            Ordering::DataSource {
                direction: Direction::Descending
            },
            OrderSource::Worksheet
        )
    );
    assert!(!descending.has(&codes::NAMES_NATURAL_DESCENDING));
    assert_eq!(descending.sheet().support, ascending.sheet().support);
}

#[test]
fn measure_names_in_data_source_order_keeps_the_measures_order() {
    // The fold lists the measures in the view's order and Measure Names has no order entry; a
    // descending order is not reversed yet, so it is reported.
    let planned = |direction: &str| {
        let view = format!("<natural-sort column='{NAMES}' direction='{direction}'/>");
        let rows = format!("({REGION} / {NAMES})");
        plan_sheet(
            &Sheet {
                view: &view,
                rows: &rows,
                cols: VALUES,
                ..Sheet::default()
            },
            None,
        )
    };
    for (direction, reported) in [("ASC", false), ("DESC", true)] {
        let planned = planned(direction);
        let sheet = planned.sheet();
        assert!(
            !sheet.orders.iter().any(|o| planned.name(&o.field) == NAMES),
            "{direction}"
        );
        assert_eq!(planned.has(&codes::NAMES_NATURAL_DESCENDING), reported);
        assert!(!planned.has(&codes::UNMATCHED_SORT), "{direction}");
    }
}

#[test]
fn a_fixed_reversed_logarithmic_axis() {
    let style = format!(
        "<style-rule element='axis'>\
         <encoding attr='space' class='0' field='{SALES}' field-type='quantitative' max='100' \
         min='10' range-type='fixed' reverse='true' scale='log' scope='cols' type='space'/>\
         <format attr='title' class='0' field='{SALES}' scope='cols' value='Revenue'/>\
         </style-rule>"
    );
    let planned = plan_sheet(
        &Sheet {
            rows: REGION,
            cols: SALES,
            style: &style,
            ..Sheet::default()
        },
        None,
    );
    let axis = &planned.sheet().table.columns.slots[0].axes[0];
    assert_eq!(
        axis.range,
        AxisRange::Fixed {
            min: "10".to_owned(),
            max: "100".to_owned()
        }
    );
    assert!(axis.reversed);
    assert_eq!(axis.scale, AxisScale::Logarithmic);
    assert_eq!(axis.title.authored.as_deref(), Some("Revenue"));
    assert_eq!(axis.title.default, "Sales");
}

#[test]
fn axis_lines_resolve_from_the_most_specific_format() {
    let style = "<style-rule element='axis'>\
         <format attr='stroke-color' value='#d4d4d4'/>\
         <format attr='stroke-color' scope='cols' value='#595959'/>\
         <format attr='tick-color' value='#00000000'/>\
         </style-rule>\
         <style-rule element='gridline'>\
         <format attr='line-visibility' scope='rows' value='off'/>\
         <format attr='stroke-color' scope='cols' value='#B4B4B4'/>\
         <format attr='line-pattern-only' scope='cols' value='dotted'/>\
         </style-rule>\
         <style-rule element='zeroline'>\
         <format attr='stroke-size' value='0'/>\
         </style-rule>";
    let planned = plan_sheet(
        &Sheet {
            rows: REGION,
            cols: SALES,
            style,
            ..Sheet::default()
        },
        None,
    );
    let lines = &planned.sheet().table.columns.slots[0].axes[0].lines;
    let drawn = |c: &str, pattern: Option<&str>| {
        Some(LineFormat::Drawn {
            color: Some(c.to_owned()),
            pattern: pattern.map(str::to_owned),
            width: None,
        })
    };
    assert_eq!(lines.ruler, drawn("#595959", None));
    assert_eq!(lines.ticks, Some(LineFormat::Hidden));
    assert_eq!(lines.grid, drawn("#b4b4b4", Some("dotted")));
    assert_eq!(lines.zero, Some(LineFormat::Hidden));
}

#[test]
fn an_axis_line_keeps_a_width_other_than_one() {
    let style = "<style-rule element='axis'>\
         <format attr='stroke-size' value='2'/>\
         <format attr='stroke-color' scope='cols' value='#595959'/>\
         <format attr='stroke-size' scope='rows' value='1'/>\
         <format attr='stroke-color' scope='rows' value='#595959'/>\
         </style-rule>\
         <style-rule element='gridline'>\
         <format attr='stroke-size' scope='cols' value='2'/>\
         </style-rule>";
    let planned = plan_sheet(
        &Sheet {
            rows: SALES,
            cols: SALES,
            style,
            ..Sheet::default()
        },
        None,
    );
    let table = &planned.sheet().table;
    let ruler = |width| {
        Some(LineFormat::Drawn {
            color: Some("#595959".to_owned()),
            pattern: None,
            width,
        })
    };
    assert_eq!(table.columns.slots[0].axes[0].lines.ruler, ruler(Some(2)));
    assert_eq!(table.rows.slots[0].axes[0].lines.ruler, ruler(None));
    // A width alone does not make a line drawn.
    assert_eq!(table.columns.slots[0].axes[0].lines.grid, None);
}
#[test]
fn dividers_are_read_per_shelf() {
    let style = "<style-rule element='table-div'>\
         <format attr='stroke-size' scope='rows' value='1'/>\
         <format attr='line-visibility' scope='rows' value='on'/>\
         <format attr='div-level' scope='rows' value='0'/>\
         <format attr='line-pattern-only' scope='rows' value='dashed'/>\
         <format attr='line-visibility' scope='cols' value='on'/>\
         <format attr='stroke-color' scope='cols' value='#E6E6E6'/>\
         <format attr='div-level' scope='cols' value='2'/>\
         </style-rule>\
         <style-rule element='header-div'>\
         <format attr='line-visibility' scope='rows' value='off'/>\
         </style-rule>";
    let planned = plan_sheet(
        &Sheet {
            rows: REGION,
            cols: SALES,
            style,
            ..Sheet::default()
        },
        None,
    );
    let table = &planned.sheet().table;
    assert_eq!(
        table.rows.dividers,
        Dividers {
            pane: Some(LineFormat::Drawn {
                color: None,
                pattern: Some("dashed".to_owned()),
                width: None,
            }),
            header: Some(LineFormat::Hidden),
            level: Some(0),
        }
    );
    assert_eq!(
        table.columns.dividers,
        Dividers {
            pane: Some(LineFormat::Drawn {
                color: Some("#e6e6e6".to_owned()),
                pattern: None,
                width: None,
            }),
            header: None,
            level: Some(2),
        }
    );
    let plain = plan_sheet(
        &Sheet {
            rows: REGION,
            cols: SALES,
            ..Sheet::default()
        },
        None,
    );
    assert!(plain.sheet().table.rows.dividers.is_default());
}

#[test]
fn table_background_is_read_and_white_is_the_default() {
    let background = |value: &str| {
        let style = format!(
            "<style-rule element='table'>\
             <format attr='background-color' value='{value}'/>\
             </style-rule>"
        );
        let planned = plan_sheet(
            &Sheet {
                rows: REGION,
                cols: SALES,
                style: &style,
                ..Sheet::default()
            },
            None,
        );
        planned.sheet().table.background.clone()
    };
    assert_eq!(background("#E5F1E4").as_deref(), Some("#e5f1e4"));
    assert_eq!(background("#f6f6f600").as_deref(), Some("#f6f6f600"));
    assert_eq!(background("#FFFFFF"), None);
    assert_eq!(background("red"), None);
}

#[test]
fn an_axis_takes_its_stored_size_and_not_another_fields() {
    let style = format!(
        "<style-rule element='axis'>\
         <format attr='height' field='{SALES}' value='24'/>\
         <format attr='width' field='{SALES}' value='80'/>\
         <format attr='height' field='[other]' value='99'/>\
         </style-rule>"
    );
    let size = |rows: &str, cols: &str| {
        let planned = plan_sheet(
            &Sheet {
                rows,
                cols,
                style: &style,
                ..Sheet::default()
            },
            None,
        );
        let table = &planned.sheet().table;
        let shelf = if cols == SALES {
            &table.columns
        } else {
            &table.rows
        };
        shelf.slots[0].axes[0].size
    };
    assert_eq!(size(REGION, SALES), Some(24));
    assert_eq!(size(SALES, REGION), Some(80));
    let bare = plan_sheet(
        &Sheet {
            rows: REGION,
            cols: SALES,
            ..Sheet::default()
        },
        None,
    );
    assert_eq!(bare.sheet().table.columns.slots[0].axes[0].size, None);
}

#[test]
fn a_header_takes_the_band_size_its_shelf_stores() {
    let style = format!(
        "<style-rule element='header'>\
         <format attr='height' field='{REGION}' value='32'/>\
         <format attr='width' field='{REGION}' value='96'/>\
         <format attr='height' field='[other]' value='99'/>\
         </style-rule>"
    );
    let band = |rows: &str, cols: &str| {
        let planned = plan_sheet(
            &Sheet {
                rows,
                cols,
                style: &style,
                ..Sheet::default()
            },
            None,
        );
        let table = &planned.sheet().table;
        let shelf = if cols == REGION {
            &table.columns
        } else {
            &table.rows
        };
        (shelf.headers[0].height, shelf.headers[0].width)
    };
    assert_eq!(band(SALES, REGION), (Some(32), None));
    assert_eq!(band(REGION, SALES), (None, Some(96)));
    let bare = plan_sheet(
        &Sheet {
            rows: REGION,
            cols: SALES,
            ..Sheet::default()
        },
        None,
    );
    assert_eq!(bare.sheet().table.rows.headers[0].width, None);
}

#[test]
fn reference_lines_are_typed() {
    let panes = format!(
        "<pane><mark class='Bar'/>\
         <reference-line axis-column='{SALES}' formula='average' id='refline0' \
         label-type='automatic' scope='per-table' value-column='{SALES}'/>\
         <reference-line axis-column='{SALES}' formula='constant' id='refline1' \
         label-type='value' scope='per-pane' value='500' value-column='{SALES}'/>\
         </pane>"
    );
    let planned = plan_sheet(
        &Sheet {
            rows: REGION,
            cols: SALES,
            panes: &panes,
            ..Sheet::default()
        },
        None,
    );
    let lines = &planned.sheet().reference_lines;
    assert_eq!(lines.len(), 2);
    let ReferenceValue::Aggregate { function, field } = &lines[0].value else {
        panic!("{:?}", lines[0].value);
    };
    assert_eq!(*function, ReferenceAggregate::Average);
    assert_eq!(planned.name(field), SALES);
    assert_eq!(lines[0].scope, ReferenceScope::Table);
    assert_eq!(planned.name(lines[0].axis.as_ref().unwrap()), SALES);
    assert_eq!(
        lines[1].value,
        ReferenceValue::Constant {
            value: "500".to_owned()
        }
    );
    assert_eq!(lines[1].scope, ReferenceScope::Pane);
    assert_eq!(lines[1].label.as_deref(), Some("value"));
    assert!(lines.iter().all(|l| l.layer == 0 && l.band_with.is_none()));
}

#[test]
fn a_box_plot_is_left_out_and_the_average_beside_it_stays() {
    let cases = [
        (
            "per-cell",
            "boxplot-mark-exclusion='false' boxplot-whisker-type='standard' formula='average'",
        ),
        // Whatever the formula is, and without one.
        ("per-pane", "boxplot-mark-exclusion='true' formula='median'"),
        ("per-table", "boxplot-whisker-type='wobbly'"),
    ];
    for (scope, attributes) in cases {
        let panes = format!(
            "<pane><mark class='Circle'/>\
             <reference-line axis-column='{SALES}' {attributes} id='refline0' \
             label-type='automatic' scope='{scope}' value-column='{SALES}'/>\
             <reference-line axis-column='{SALES}' formula='average' id='refline1' \
             label-type='none' scope='per-pane' value-column='{SALES}'/>\
             </pane>"
        );
        let planned = plan_sheet(
            &Sheet {
                rows: REGION,
                cols: SALES,
                panes: &panes,
                ..Sheet::default()
            },
            None,
        );
        let lines = &planned.sheet().reference_lines;
        assert_eq!(lines.len(), 1, "{scope}: {lines:?}");
        assert!(lines[0].id.as_str().ends_with("/2"), "{}", lines[0].id);
        let ReferenceValue::Aggregate { function, .. } = &lines[0].value else {
            panic!("{:?}", lines[0].value);
        };
        assert_eq!(*function, ReferenceAggregate::Average);
        let left_out: Vec<_> = planned
            .plans
            .diagnostics
            .iter()
            .filter(|d| d.code == codes::UNSUPPORTED_REFERENCE_LINE)
            .map(|d| (d.node.as_ref().unwrap().as_str(), d.message.as_str()))
            .collect();
        let reason = "a reference line is left out: it is a box plot";
        assert_eq!(left_out, [("refline:Sheet 1/1/1", reason)], "{scope}");
        assert_eq!(planned.sheet().support, SupportLevel::Approximate);
    }
}

#[test]
fn reference_formats_are_read_per_line_and_per_band() {
    let panes = format!(
        "<pane><mark class='Bar'/>\
         <reference-line axis-column='{SALES}' formula='min' id='refline0' paired-id='refline1' \
         scope='per-pane' value-column='{SALES}'/>\
         <reference-line axis-column='{SALES}' formula='max' id='refline1' paired-id='refline0' \
         scope='per-pane' value-column='{SALES}'/>\
         <reference-line axis-column='{SALES}' formula='average' id='refline2' \
         scope='per-pane' value-column='{SALES}'/>\
         </pane>"
    );
    let style = "<style-rule element='refline'>\
         <format attr='stroke-size' value='2'/>\
         <format attr='stroke-color' id='refline2' value='#555555'/>\
         <format attr='line-pattern-only' id='refline2' value='dotted'/>\
         </style-rule>\
         <style-rule element='refband'>\
         <format attr='fill-color' value='#000000'/>\
         <format attr='fill-color' id='refline0' value='#f9f9f9'/>\
         <format attr='line-visibility' id='refline0' value='off'/>\
         </style-rule>";
    let planned = plan_sheet(
        &Sheet {
            rows: REGION,
            cols: SALES,
            panes: &panes,
            style,
            ..Sheet::default()
        },
        None,
    );
    let lines = &planned.sheet().reference_lines;
    assert_eq!(lines[0].band_with.as_ref(), Some(&lines[1].id));
    // A band's format is keyed by its first edge; the rule without an id does not apply to it.
    assert_eq!(lines[0].band_style.fill.as_deref(), Some("#f9f9f9"));
    assert_eq!(lines[0].band_style.line_visible, Some(false));
    assert!(lines[1].band_style.is_empty());
    assert!(lines[2].band_style.is_empty());
    // A line's format is the general rule, then its own.
    assert_eq!(lines[2].style.stroke_size.as_deref(), Some("2"));
    assert_eq!(lines[2].style.stroke_color.as_deref(), Some("#555555"));
    assert_eq!(lines[2].style.pattern.as_deref(), Some("dotted"));
    assert_eq!(lines[0].style.stroke_size.as_deref(), Some("2"));
    assert!(lines[0].style.stroke_color.is_none());
}

#[test]
fn label_and_tooltip_templates_resolve_their_fields() {
    let panes = format!(
        "<pane><mark class='Bar'/><encodings><text column='{SALES}'/></encodings>\
         <customized-label><formatted-text><run>&lt;{SALES}&gt;</run></formatted-text></customized-label>\
         <customized-tooltip><formatted-text><run fontcolor='#333333'>Sales: </run>\
         <run bold='true'>&lt;{SALES}&gt;</run></formatted-text></customized-tooltip>\
         <style><style-rule element='mark'><format attr='mark-labels-show' value='true'/></style-rule></style>\
         </pane>"
    );
    let planned = plan_sheet(
        &Sheet {
            rows: REGION,
            cols: SALES,
            panes: &panes,
            ..Sheet::default()
        },
        None,
    );
    let layer = planned.layer(0);
    assert!(layer.label.shown);
    let label = layer.label.template.as_ref().expect("label template");
    assert!(
        matches!(&label.parts[..], [TemplatePart::Field { field, .. }] if planned.name(field) == SALES)
    );
    let tooltip = layer.tooltip.as_ref().expect("tooltip");
    assert!(tooltip.shown);
    let parts = &tooltip.template.as_ref().expect("tooltip template").parts;
    assert_eq!(parts.len(), 2);
    let TemplatePart::Text { text, style } = &parts[0] else {
        panic!("{parts:?}");
    };
    assert_eq!(text, "Sales: ");
    assert_eq!(style.color.as_deref(), Some("#333333"));
    let TemplatePart::Field { field, style } = &parts[1] else {
        panic!("{parts:?}");
    };
    assert_eq!(planned.name(field), SALES);
    assert_eq!(style.bold, Some(true));
}

#[test]
fn a_tooltip_writes_literal_whitespace_and_its_fields_in_their_cell_format() {
    let panes = format!(
        "<pane><mark class='Bar'/><encodings><tooltip column='{PROFIT}'/></encodings>\
         <customized-tooltip><formatted-text><run>Profit: &lt;{PROFIT}&gt;</run>\
         <run fontsize='3'>Æ </run></formatted-text></customized-tooltip></pane>"
    );
    let style = format!(
        "<style-rule element='cell'><format attr='text-format' field='{PROFIT}' value='c&quot;$&quot;#,##0'/></style-rule>"
    );
    let planned = plan_sheet(
        &Sheet {
            rows: REGION,
            cols: SALES,
            style: &style,
            panes: &panes,
            ..Sheet::default()
        },
        None,
    );
    let layer = planned.layer(0);
    let parts = &layer
        .tooltip
        .as_ref()
        .unwrap()
        .template
        .as_ref()
        .unwrap()
        .parts;
    let TemplatePart::Text { text, .. } = parts.last().unwrap() else {
        panic!("{parts:?}");
    };
    assert_eq!(text, " ");
    let formats: Vec<&str> = layer
        .value_formats
        .iter()
        .map(|v| v.format.as_str())
        .collect();
    assert_eq!(formats, ["c\"$\"#,##0"]);
}

#[test]
fn a_shelf_field_whose_cell_format_is_not_its_axis_format_has_its_value_format() {
    let panes = format!(
        "<pane><mark class='Bar'/><customized-tooltip><formatted-text>\
         <run>&lt;{SALES}&gt;</run></formatted-text></customized-tooltip></pane>"
    );
    let cell = |field: &str, value: &str| {
        format!(
            "<style-rule element='cell'><format attr='text-format' field='{field}' value='{value}'/></style-rule>"
        )
    };
    let formats = |style: &str| -> Vec<String> {
        plan_sheet(
            &Sheet {
                rows: REGION,
                cols: SALES,
                style,
                panes: &panes,
                ..Sheet::default()
            },
            None,
        )
        .layer(0)
        .value_formats
        .iter()
        .map(|v| v.format.clone())
        .collect()
    };
    assert_eq!(formats(&cell(SALES, "n#,##0.00")), ["n#,##0.00"]);
    let both = format!(
        "{}<style-rule element='label'><format attr='text-format' field='{SALES}' value='n#,##0.00'/></style-rule>",
        cell(SALES, "n#,##0.00")
    );
    assert!(formats(&both).is_empty(), "the axis writes it so already");
    let label_set = format!(
        "{}<style-rule element='label'><format attr='text-format' field='{SALES}' value='N'/></style-rule>",
        cell(SALES, "c&quot;$&quot;#,##0")
    );
    assert!(
        formats(&label_set).is_empty(),
        "a label format the worksheet sets is the one a tooltip writes"
    );
    assert!(formats("").is_empty());
    assert!(
        formats(&cell(SALES, "")).is_empty(),
        "an empty number format is Automatic, not blank text"
    );
    let label_automatic = format!(
        "{}<style-rule element='label'><format attr='text-format' field='{SALES}' value=''/></style-rule>",
        cell(SALES, "n#,##0.00")
    );
    assert_eq!(
        formats(&label_automatic),
        ["n#,##0.00"],
        "a label format set back to Automatic is not set"
    );
    let totals = format!(
        "<style-rule element='cell'><format attr='text-format' data-class='subtotal' field='{SALES}' value='n#,##0,,M'/></style-rule>"
    );
    assert!(
        formats(&totals).is_empty(),
        "a subtotal's format is not the marks'"
    );
}

#[test]
fn a_shelf_field_on_the_marks_card_with_a_label_format_is_written_in_it_by_a_tooltip() {
    let panes = format!(
        "<pane><mark class='Bar'/><encodings><color column='{SALES}'/></encodings>\
         <customized-tooltip><formatted-text><run>&lt;{SALES}&gt;</run></formatted-text>\
         </customized-tooltip></pane>"
    );
    let formats = |style: &str| -> Vec<String> {
        plan_sheet(
            &Sheet {
                rows: REGION,
                cols: SALES,
                style,
                panes: &panes,
                ..Sheet::default()
            },
            None,
        )
        .layer(0)
        .value_formats
        .iter()
        .map(|v| v.format.clone())
        .collect()
    };
    let cell = format!(
        "<style-rule element='cell'><format attr='text-format' field='{SALES}' value='n&quot;+&quot;#,##0'/></style-rule>"
    );
    assert_eq!(formats(&cell), ["n\"+\"#,##0"]);
    let both = format!(
        "{cell}<style-rule element='label'><format attr='text-format' field='{SALES}' value='n#,##0'/></style-rule>"
    );
    assert!(
        formats(&both).is_empty(),
        "the label format is the one its axis writes"
    );
}

#[test]
fn a_parameter_on_the_marks_card_is_written_in_its_display_format() {
    const PARAMETER: &str = "<column caption='Year' datatype='integer' default-format='n0;-0' \
         name='[Parameter 1]' param-domain-type='list' role='measure' type='quantitative' value='2020'>\
         <calculation class='tableau' formula='2020'/></column>";
    let sheet = Sheet {
        rows: REGION,
        cols: SALES,
        panes: "<pane><mark class='Bar'/><encodings><lod column='[Parameters].[Parameter 1]'/>\
                </encodings></pane>",
        ..Sheet::default()
    };
    let planned = plan_with_parameter(&sheet, PARAMETER);
    let formats: Vec<&str> = planned
        .layer(0)
        .value_formats
        .iter()
        .map(|v| v.format.as_str())
        .collect();
    assert_eq!(formats, ["n0;-0"]);
    assert!(planned.layer(0).channels[0].field.continuous);
}

const PARAM: &str = "[Parameters].[Parameter 1]";

fn plan_with_parameter(sheet: &Sheet<'_>, parameter: &str) -> Planned {
    let xml = sheet
        .xml()
        .replacen(
            "<datasources><datasource caption='Synthetic' name='ds'>",
            &format!(
                "<datasources><datasource hasconnection='false' inline='true' name='Parameters' \
                 version='18.1'>{parameter}</datasource><datasource caption='Synthetic' name='ds'>"
            ),
            1,
        )
        .replacen(
            "<datasource-dependencies datasource='ds'>",
            &format!(
                "<datasource-dependencies datasource='Parameters'>{parameter}</datasource-dependencies>\
                 <datasource-dependencies datasource='ds'>"
            ),
            1,
        );
    plan_xml(&xml, None)
}

fn parameter_column(data_type: &str, field_type: &str, value: &str) -> String {
    format!(
        "<column name='[Parameter 1]' datatype='{data_type}' {field_type} \
         param-domain-type='list' role='measure' value='{value}'>\
         <calculation class='tableau' formula='{value}'/></column>"
    )
}

#[test]
fn parameter_continuity_on_each_marks_card_channel_follows_its_type() {
    let panes = format!(
        "<pane><mark class='Bar'/><encodings><color column='{PARAM}'/>\
         <size column='{PARAM}'/><shape column='{PARAM}'/><lod column='{PARAM}'/>\
         <tooltip column='{PARAM}'/><text column='{PARAM}'/><path column='{PARAM}'/>\
         <wedge-size column='{PARAM}'/><lod column='{NAMES}'/></encodings></pane>"
    );
    for (data_type, field_type, value, expected) in [
        ("string", "type='nominal'", "&quot;apple&quot;", false),
        ("boolean", "type='nominal'", "true", false),
        ("integer", "type='ordinal'", "37", false),
        ("integer", "", "37", false),
        ("integer", "type='quantitative'", "37", true),
        ("real", "type='quantitative'", "2.75", true),
        ("date", "type='quantitative'", "#2001-02-03#", true),
    ] {
        let planned = plan_with_parameter(
            &Sheet {
                rows: REGION,
                cols: SALES,
                panes: &panes,
                ..Sheet::default()
            },
            &parameter_column(data_type, field_type, value),
        );
        let channels = &planned.layer(0).channels;
        let names = channels.iter().find(|c| planned.name(&c.field) == NAMES);
        assert!(!names.expect("Measure Names").field.continuous);
        let table = &planned.sheet().table;
        assert!(!table.rows.headers[0].field.continuous);
        assert!(table.columns.slots[0].axes[0].field.continuous);
        for channel in [
            Channel::Color,
            Channel::Size,
            Channel::Shape,
            Channel::Detail,
            Channel::Tooltip,
            Channel::Label,
            Channel::Path,
            Channel::Angle,
        ] {
            let binding = channels
                .iter()
                .find(|c| c.channel == channel && planned.name(&c.field) == PARAM)
                .expect("parameter binding");
            assert_eq!(
                binding.field.continuous, expected,
                "{data_type}, {field_type}, {channel:?}"
            );
        }
    }
}

#[test]
fn parameter_on_a_shelf_stays_a_visible_header_but_detail_is_continuous() {
    let style = format!(
        "<style-rule element='axis'><format attr='display' field='{PARAM}' \
         scope='cols' value='false'/></style-rule>"
    );
    let panes = format!(
        "<pane><mark class='Automatic'/><encodings><lod column='{PARAM}'/></encodings></pane>"
    );
    for (rows, cols) in [("", PARAM), (PARAM, "")] {
        let planned = plan_with_parameter(
            &Sheet {
                rows,
                cols,
                panes: &panes,
                style: &style,
                ..Sheet::default()
            },
            &parameter_column("integer", "type='quantitative'", "37"),
        );
        let table = &planned.sheet().table;
        let shelf = if rows.is_empty() {
            &table.columns
        } else {
            &table.rows
        };
        assert!(shelf.slots.is_empty());
        assert_eq!(shelf.headers.len(), 1);
        assert_eq!(planned.name(&shelf.headers[0].field), PARAM);
        assert!(!shelf.headers[0].field.continuous);
        assert!(shelf.headers[0].visible);
        // An automatic mark reads the shelf's own entry: discrete, so Text and not Bar.
        assert_eq!(planned.layer(0).mark, MarkType::Text);
        assert!(planned.layer(0).channels[0].field.continuous);
    }
}

#[test]
fn a_folded_parameter_keeps_its_header_and_does_not_share_the_measure_axis() {
    let cols = format!("({SALES} + {PARAM})");
    let style = format!(
        "<style-rule element='axis'><encoding attr='space' class='0' field='{PARAM}' \
         field-type='quantitative' fold='true' scope='cols' synchronized='true' \
         type='space'/></style-rule>"
    );
    let panes = format!(
        "<pane><mark class='Bar'/><encodings><tooltip column='{PARAM}'/></encodings></pane>"
    );
    let planned = plan_with_parameter(
        &Sheet {
            cols: &cols,
            panes: &panes,
            style: &style,
            ..Sheet::default()
        },
        &parameter_column("integer", "type='quantitative'", "37"),
    );
    let columns = &planned.sheet().table.columns;
    assert_eq!(columns.slots.len(), 1);
    assert_eq!(
        planned.names(columns.slots[0].axes.iter().map(|a| &a.field)),
        [SALES]
    );
    assert!(columns.slots[0].dual.is_none());
    assert_eq!(columns.headers.len(), 1);
    assert_eq!(planned.name(&columns.headers[0].field), PARAM);
    assert!(!columns.headers[0].field.continuous);
    assert!(columns.headers[0].visible);
    assert!(planned.layer(0).channels[0].field.continuous);
}

#[test]
fn colour_assignments_map_members_to_colours() {
    let style = format!(
        "<style-rule element='mark'>\
         <encoding attr='color' field='{SEGMENT}' palette='palette_one' type='palette'>\
         <map to='#112233'><bucket>&quot;A&quot;</bucket></map>\
         <map to='#445566'><bucket>&quot;B&quot;</bucket></map>\
         </encoding></style-rule>"
    );
    let planned = bars(true, &style);
    let color = planned.layer(0).color.as_ref().expect("colour");
    assert_eq!(planned.name(color.field.as_ref().unwrap()), SEGMENT);
    let Some(ColorScheme::Categorical {
        palette,
        assignments,
    }) = &color.scheme
    else {
        panic!("{:?}", color.scheme);
    };
    assert_eq!(palette.as_deref(), Some("palette_one"));
    let pairs: Vec<(&str, &str)> = assignments
        .iter()
        .map(|a| (a.member.as_str(), a.value.as_str()))
        .collect();
    assert_eq!(pairs, [("\"A\"", "#112233"), ("\"B\"", "#445566")]);

    let ramp = format!(
        "<style-rule element='mark'>\
         <encoding attr='color' field='{PROFIT}' num-steps='4' reverse='true' type='custom-interpolated'>\
         <color-palette custom='true' name='' type='ordered-diverging'>\
         <color>#000000</color><color>#ffffff</color></color-palette>\
         </encoding></style-rule>"
    );
    let panes = format!(
        "<pane><mark class='Bar'/><encodings><color column='{PROFIT}'/></encodings></pane>"
    );
    let planned = plan_sheet(
        &Sheet {
            rows: REGION,
            cols: SALES,
            style: &ramp,
            panes: &panes,
            ..Sheet::default()
        },
        None,
    );
    let color = planned.layer(0).color.as_ref().expect("colour");
    let Some(ColorScheme::Ramp {
        colors,
        steps,
        reversed,
        diverging,
        ..
    }) = &color.scheme
    else {
        panic!("{:?}", color.scheme);
    };
    assert_eq!(colors, &["#000000", "#ffffff"]);
    assert_eq!(*steps, Some(4));
    assert!(*reversed);
    assert_eq!(*diverging, Some(true));
}

/// Each step of the inference rule, offline.
#[test]
fn automatic_marks_are_inferred_by_rule() {
    let cross = format!("({REGION} / {MONTH})");
    let cases: [(&str, &str, &str, MarkType); 9] = [
        ("map", LATITUDE, LONGITUDE, MarkType::Circle),
        ("text table", REGION, YEAR, MarkType::Text),
        ("date axis", SALES, MONTH, MarkType::Line),
        ("continuous date part", SALES, MONTH_PART, MarkType::Line),
        ("transposed date part", MONTH_PART, SALES, MarkType::Line),
        ("date axis across the pane", SALES, &cross, MarkType::Line),
        ("scatter", SALES, PROFIT, MarkType::Circle),
        ("date header", SALES, YEAR, MarkType::Line),
        ("bars", SALES, REGION, MarkType::Bar),
    ];
    for (case, rows, cols, mark) in cases {
        let planned = automatic(rows, cols);
        let layer = planned.layer(0);
        assert_eq!(layer.mark, mark, "{case}");
        assert_eq!(layer.mark_source, MarkSource::Inferred, "{case}");
        assert_eq!(layer.inferred_mark, Some(mark), "{case}");
        let inferred = planned
            .plans
            .diagnostics
            .iter()
            .filter(|d| d.code == codes::INFERRED_MARK)
            .count();
        assert_eq!(inferred, 1, "{case}");
    }
}

/// Without an axis, a measure on Size makes Tableau's automatic mark a square (a heat map or a
/// treemap), not text: 14 of 14 captured sheets of that shape.
#[test]
fn an_automatic_mark_sized_without_axes_is_a_square() {
    let sized = |size: &str| {
        let panes = format!(
            "<pane><mark class='Automatic'/><encodings><size column='{size}'/></encodings></pane>"
        );
        plan_sheet(
            &Sheet {
                rows: REGION,
                cols: YEAR,
                panes: &panes,
                ..Sheet::default()
            },
            None,
        )
        .layer(0)
        .mark
    };
    assert_eq!(sized(SALES), MarkType::Square);
    assert_eq!(sized(SEGMENT), MarkType::Text);
}

/// Polygons plan as marks, except on latitude and longitude, generated or the author's, where
/// Tableau draws them over a map.
#[test]
fn a_polygon_plans_unless_it_is_on_a_map() {
    let panes = "<pane><mark class='Polygon'/></pane>";
    let polygon = |rows: &str, cols: &str| {
        plan_sheet(
            &Sheet {
                rows,
                cols,
                panes,
                ..Sheet::default()
            },
            None,
        )
    };
    let plain = polygon(SALES, PROFIT);
    assert_eq!(plain.layer(0).mark, MarkType::Polygon);
    assert_ne!(plain.sheet().support, SupportLevel::Unsupported);
    assert!(!plain.has(&codes::UNSUPPORTED_MARK));
    let generated = polygon(LATITUDE, LONGITUDE);
    assert!(generated.has(&codes::UNSUPPORTED_MARK));
    assert_eq!(generated.sheet().support, SupportLevel::Unsupported);
    let xml = Sheet {
        rows: SALES,
        cols: PROFIT,
        panes,
        ..Sheet::default()
    }
    .xml()
    .replace(
        "name='[Profit]' role='measure'",
        "name='[Profit]' role='measure' semantic-role='[Geographical].[Longitude]'",
    );
    let authored = plan_xml(&xml, None);
    assert!(authored.has(&codes::UNSUPPORTED_MARK));
    assert_eq!(authored.sheet().support, SupportLevel::Unsupported);
}

#[test]
fn a_map_with_a_geometry_is_a_filled_map_and_unsupported() {
    let panes = "<pane><mark class='Automatic'/><encodings>\
                 <geometry column='[ds].[Geometry (generated)]'/></encodings></pane>";
    let planned = plan_sheet(
        &Sheet {
            rows: LATITUDE,
            cols: LONGITUDE,
            panes,
            ..Sheet::default()
        },
        None,
    );
    assert_eq!(planned.layer(0).mark, MarkType::FilledMap);
    assert_eq!(planned.sheet().support, SupportLevel::Unsupported);
    assert!(planned.has(&codes::MAP));
}

/// Tableau writes a map's marks card for all layers as the first pane, with only the fields every
/// layer holds too, and draws no marks of its own for it.
#[test]
fn a_maps_marks_card_for_all_layers_is_in_no_cell() {
    let panes = "<pane id='1'><mark class='Automatic'/><encodings>\
                 <lod column='[ds].[none:Region:nk]'/></encodings></pane>\
                 <pane id='0'><mark class='Multipolygon'/><encodings>\
                 <lod column='[ds].[none:Region:nk]'/>\
                 <geometry column='[ds].[Geometry (generated)]'/></encodings></pane>\
                 <pane id='2'><mark class='Automatic'/><encodings>\
                 <size column='[ds].[sum:Sales:qk]'/>\
                 <lod column='[ds].[none:Region:nk]'/></encodings></pane>";
    let layers = |rows: &str| {
        let planned = plan_sheet(
            &Sheet {
                rows,
                cols: LONGITUDE,
                panes,
                ..Sheet::default()
            },
            None,
        );
        planned.sheet().table.grid.cells[0].layers.clone()
    };
    assert_eq!(layers(LATITUDE), [1, 2]);
    // Shelves that hold anything other than the generated coordinates keep every card.
    assert_eq!(layers(&format!("({REGION} / {LATITUDE})")), [0, 1, 2]);
    // A map of one card keeps it.
    let plain = automatic(LATITUDE, LONGITUDE);
    assert_eq!(plain.sheet().table.grid.cells[0].layers, [0]);
}
#[test]
fn automatic_marks_come_from_the_report_and_are_compared() {
    let rows: &[&str] = &[SALES];
    let cols: &[&str] = &[REGION];
    let report = capture(rows, cols, &[("circle", &[])]);
    let sheet = Sheet {
        rows: SALES,
        cols: REGION,
        ..Sheet::default()
    };
    let planned = plan_sheet(&sheet, Some(&report));
    let layer = planned.layer(0);
    assert_eq!(layer.mark, MarkType::Circle);
    assert_eq!(layer.mark_source, MarkSource::Report);
    assert_eq!(layer.inferred_mark, Some(MarkType::Bar));
    assert!(!planned.has(&codes::INFERRED_MARK));
    assert_eq!(planned.sheet().support, SupportLevel::Exact);

    let comparison = compare(&planned.plans, &planned.model, &report);
    assert_eq!(comparison.summary.with_report, 1);
    assert_eq!(comparison.summary.agreeing, 1);
    assert_eq!(comparison.summary.inference.cards, 1);
    assert_eq!(comparison.summary.inference.agreeing, 0);
    assert_eq!(
        comparison.summary.inference.misses[0].inferred,
        MarkType::Bar
    );

    let wrong = capture(&[SALES, PROFIT], cols, &[("bar", &[("color", SEGMENT)])]);
    let planned = plan_sheet(&sheet, Some(&wrong));
    let comparison = compare(&planned.plans, &planned.model, &wrong);
    assert_eq!(comparison.summary.agreeing, 0);
    let kinds: Vec<DisagreementKind> = comparison.worksheets[0]
        .disagreements
        .iter()
        .map(|d| d.kind)
        .collect();
    assert!(kinds.contains(&DisagreementKind::RowFields), "{kinds:?}");
    assert!(
        kinds.contains(&DisagreementKind::MissingChannel),
        "{kinds:?}"
    );
}

#[test]
fn unknown_references_are_reported_not_dropped() {
    let planned = automatic("[ds].[none:Missing:nk]", SALES);
    let sheet = planned.sheet();
    assert!(sheet.table.rows.headers.is_empty());
    assert!(
        planned
            .plans
            .diagnostics
            .iter()
            .any(|d| d.code == codes::UNRESOLVED_FIELD && d.severity != Severity::Info)
    );
    assert_ne!(sheet.support, SupportLevel::Exact);
}

#[test]
fn several_colour_fields_make_a_combination_with_its_palette() {
    let panes = format!(
        "<pane><mark class='Bar'/><encodings>\
         <color column='{REGION}'/><color column='{SEGMENT}'/></encodings></pane>"
    );
    let style = format!(
        "<style-rule element='mark'>\
         <encoding attr='color' field='{SEGMENT}&#10;{REGION}' type='palette'>\
         <map to='#112233'><multibucket><bucket>&quot;A&quot;</bucket><bucket>&quot;East&quot;</bucket></multibucket>\
         <multibucket><bucket>&quot;B&quot;</bucket><bucket>&quot;East&quot;</bucket></multibucket></map>\
         <map to='#445566'><multibucket><bucket>&quot;A&quot;</bucket><bucket>&quot;West&quot;</bucket></multibucket></map>\
         </encoding></style-rule>"
    );
    let sheet = |style: &str| {
        plan_sheet(
            &Sheet {
                rows: REGION,
                cols: SALES,
                style,
                panes: &panes,
                ..Sheet::default()
            },
            None,
        )
    };
    let planned = sheet(&style);
    let combination = planned
        .layer(0)
        .color
        .as_ref()
        .unwrap()
        .combination
        .as_ref();
    let combination = combination.expect("a combination");
    let names: Vec<String> = combination.fields.iter().map(|f| planned.name(f)).collect();
    assert_eq!(
        names,
        [SEGMENT, REGION],
        "the palette's order, not the shelf's"
    );
    let tuples: Vec<(Vec<&str>, &str)> = combination
        .assignments
        .iter()
        .map(|a| {
            (
                a.members.iter().map(String::as_str).collect(),
                a.value.as_str(),
            )
        })
        .collect();
    assert_eq!(
        tuples,
        [
            (vec!["\"A\"", "\"East\""], "#112233"),
            (vec!["\"B\"", "\"East\""], "#112233"),
            (vec!["\"A\"", "\"West\""], "#445566"),
        ]
    );

    let planned = sheet("");
    let combination = planned
        .layer(0)
        .color
        .as_ref()
        .unwrap()
        .combination
        .as_ref();
    let combination = combination.expect("a combination without a palette");
    let names: Vec<String> = combination.fields.iter().map(|f| planned.name(f)).collect();
    assert_eq!(names, [REGION, SEGMENT], "the shelf's order");
    assert!(combination.assignments.is_empty());
}
