use rfm_ir::NodeId;
use rfm_ir::oracle::{Point, TextLine, TextRun};
use rfm_ir::plan::{ColumnRef, ExistenceRule, MeasureValuesMember, RowExistence, TotalKind};
use serde_json::{Value, json};

use super::*;

// --- Builders: synthetic data only ------------------------------------------------------------

fn id(name: &str) -> NodeId {
    NodeId::parse(&format!("ci:{name}")).unwrap()
}

fn column(name: &str, field: &str, value_type: ScalarType, source: ResultSource) -> ResultColumn {
    ResultColumn {
        name: name.to_owned(),
        instance: id(&name.to_lowercase().replace(' ', "_")),
        oracle_field: field.to_owned(),
        value_type,
        source,
    }
}

fn group(name: &str, field: &str) -> ResultColumn {
    column(
        name,
        field,
        ScalarType::String,
        ResultSource::GroupBy {
            column: ColumnRef {
                table: "T".to_owned(),
                column: name.to_owned(),
            },
        },
    )
}

fn measure(name: &str, field: &str) -> ResultColumn {
    column(
        name,
        field,
        ScalarType::Real,
        ResultSource::Measure {
            name: name.to_owned(),
        },
    )
}

fn query(result: Vec<ResultColumn>) -> QueryPlan {
    QueryPlan {
        table: "T".to_owned(),
        group_by: Vec::new(),
        computed_dimensions: Vec::new(),
        computed_filters: Vec::new(),
        filters: Vec::new(),
        measure_filters: Vec::new(),
        lods: Vec::new(),
        measures: Vec::new(),
        table_calcs: Vec::new(),
        table_calc_filters: Vec::new(),
        measure_names: None,
        full_ranges: Vec::new(),
        padded_along: Vec::new(),
        dense_along: Vec::new(),
        row_existence: RowExistence {
            rule: ExistenceRule::Rows,
            column: "@rows".to_owned(),
        },
        grains: Vec::new(),
        result,
        sets: Vec::new(),
        text_ranks: Vec::new(),
        manual_ranks: Vec::new(),
        undecided_extremes: Vec::new(),
        order_values: Vec::new(),
    }
}

fn rows_total(across: &ResultColumn, total_query: &QueryPlan) -> TotalPlan {
    TotalPlan {
        kind: TotalKind::Rows,
        across: vec![across.instance.clone()],
        query: Some(total_query.clone()),
        blockers: Vec::new(),
        module: None,
    }
}

/// A worksheet of Segment and Region with the average of Sales; the total is across Region.
fn worksheet() -> (QueryPlan, TotalPlan, QueryPlan) {
    let segment = group("Segment", "[ds].[none:Segment:nk]");
    let region = group("Region", "[ds].[none:Region:nk]");
    let sales = measure("Avg Sales", "[ds].[avg:Sales:qk]");
    let sheet = query(vec![segment.clone(), region.clone(), sales.clone()]);
    let total_query = query(vec![segment, sales]);
    let total = rows_total(&region, &total_query);
    (sheet, total, total_query)
}

fn cell(value: &Value, formatted: &str) -> Value {
    json!({"value": value, "formatted": formatted})
}

fn capture(columns: &Value, rows: &[Vec<Value>]) -> OracleCapture {
    serde_json::from_value(json!({
        "schemaVersion": rfm_ir::oracle::ORACLE_SCHEMA_VERSION,
        "source": {
            "viewUrl": "https://example.test/views/Book/Dash",
            "workbook": "Book",
            "initialSheet": "Dash",
            "publishedSheets": [],
            "viewport": {"width": 1, "height": 1}
        },
        "provenance": {
            "capturedAt": "2030-01-01T00:00:00Z",
            "browser": {"name": "b", "version": "1", "userAgent": "u"},
            "harnessVersion": "0",
            "embeddingApi": "https://example.test/api.js"
        },
        "timings": {"firstInteractiveMs": 0, "loadAttempts": 1, "totalMs": 0},
        "parameters": [],
        "scenarios": [{
            "id": "default",
            "steps": [],
            "state": {"activeSheet": "Dash", "parameters": [], "selections": [], "filters": []},
            "sheets": [{
                "name": "Dash",
                "sheetType": "dashboard",
                "worksheets": [{
                    "name": "Sheet",
                    "data": {
                        "status": "captured",
                        "columns": columns,
                        "rowCount": rows.len(),
                        "rows": rows,
                    },
                    "timings": {"readMs": 1}
                }],
                "timings": {}
            }],
            "timings": {"totalMs": 1, "stepsMs": []}
        }],
        "diagnostics": []
    }))
    .unwrap()
}

/// The marks: two segments in two regions each.
fn sales_capture() -> OracleCapture {
    let row = |segment: (&str, &str), region: &str, sales: f64| {
        vec![
            cell(&json!(segment.0), segment.1),
            cell(&json!(region), region),
            cell(&json!(sales), &format!("{sales:.2}")),
        ]
    };
    capture(
        &json!([
            {"fieldName": "Segment", "fieldId": "[ds].[none:Segment:nk]", "dataType": "string"},
            {"fieldName": "Region", "fieldId": "[ds].[none:Region:nk]", "dataType": "string"},
            {"fieldName": "AVG(Sales)", "fieldId": "[ds].[avg:Sales:qk]", "dataType": "float"}
        ]),
        &[
            row(("s1", "Seg One"), "r1", 10.0),
            row(("s1", "Seg One"), "r2", 30.0),
            row(("s2", "s2"), "r1", 5.0),
            row(("s2", "s2"), "r2", 7.0),
        ],
    )
}

fn run(text: &str, cell: Option<u32>) -> TextRun {
    TextRun {
        text: text.to_owned(),
        font_family: "Tableau Book".to_owned(),
        font_size_px: 12.0,
        font_weight: 400,
        italic: false,
        underline: false,
        color: "#333333".to_owned(),
        cell,
    }
}

/// A tooltip whose lines are laid out as a table, `label:` and value in two cells.
fn tooltip(lines: &[(&str, &str)]) -> TooltipSample {
    TooltipSample {
        point: Point { x: 1.0, y: 1.0 },
        lines: lines
            .iter()
            .map(|(label, value)| TextLine {
                align: None,
                runs: vec![run(&format!("{label}:"), Some(0)), run(value, Some(1))],
                rows: None,
            })
            .collect(),
        actions: Vec::new(),
        embedded_viz: false,
        command_buttons: None,
        rect: None,
        viz: None,
    }
}

fn judge_rows(
    capture: &OracleCapture,
    tooltips: &[TooltipSample],
    rows: &[Vec<DaxValue>],
) -> TotalGate {
    let (sheet, total, total_query) = worksheet();
    let tooltips: Vec<&TooltipSample> = tooltips.iter().collect();
    judge(
        capture,
        "default",
        "Sheet",
        &sheet,
        &total,
        &total_query,
        &["[Segment]", "[Avg Sales]"],
        rows,
        &tooltips,
    )
}

fn text(value: &str) -> DaxValue {
    DaxValue::String(value.to_owned())
}

fn segment_tooltips() -> [TooltipSample; 2] {
    [
        tooltip(&[
            ("Segment", "Seg One"),
            ("Region", "All"),
            ("Avg. Sales", "20.00"),
        ]),
        tooltip(&[("Segment", "s2"), ("Region", "All"), ("Avg. Sales", "6.00")]),
    ]
}

// --- The number Tableau shows -----------------------------------------------------------------

#[test]
fn shown_numbers_are_read_with_their_precision_and_units() {
    let read = |t: &str| shown(t).map(|s| (s.number, s.decimals, s.scale));
    assert_eq!(read("1,234.50"), Some((1234.5, 2, 1.0)));
    assert_eq!(read("$1,234"), Some((1234.0, 0, 1.0)));
    assert_eq!(read("-12.3%"), Some((-12.3, 1, 100.0)));
    assert_eq!(read("(4.5)"), Some((-4.5, 1, 1.0)));
    assert_eq!(read("$12.3K"), Some((12.3, 1, 1e-3)));
    assert_eq!(read("Seg One"), None);
    assert_eq!(read("Profit 12"), None);
    assert!(displays_as(0.80416, shown("80.42%").unwrap()));
    assert!(!displays_as(0.8043, shown("80.42%").unwrap()));
    assert!(displays_as(12_349.0, shown("12.3K").unwrap()));
}

#[test]
fn an_aggregate_label_is_the_one_the_tooltip_gives() {
    assert!(measure_labels("AVG(Sales)").contains(&"Avg. Sales".to_owned()));
    assert!(measure_labels("SUM(Sales)").contains(&"Sales".to_owned()));
    assert!(measure_labels("AGG(Ratio)").contains(&"Ratio".to_owned()));
}

// --- The gate ---------------------------------------------------------------------------------

#[test]
fn an_average_total_matches_its_tooltip() {
    // The average across regions is not the sum of the marks (40 for s1).
    let rows = vec![
        vec![text("s1"), DaxValue::Double(20.0)],
        vec![text("s2"), DaxValue::Double(6.0)],
    ];
    let gate = judge_rows(&sales_capture(), &segment_tooltips(), &rows);
    assert_eq!(gate.outcome, GateOutcome::Pass, "{gate:#?}");
    assert_eq!((gate.tooltips, gate.compared, gate.matched), (2, 2, 2));
}

#[test]
fn the_sum_of_the_marks_fails() {
    let (_, _, total_query) = worksheet();
    let marks = vec![
        vec![text("s1"), text("r1"), DaxValue::Double(10.0)],
        vec![text("s1"), text("r2"), DaxValue::Double(30.0)],
        vec![text("s2"), text("r1"), DaxValue::Double(5.0)],
        vec![text("s2"), text("r2"), DaxValue::Double(7.0)],
    ];
    let (names, rows) = sum_of_marks(
        &total_query,
        &["[Segment]", "[Region]", "[Avg Sales]"],
        &marks,
    )
    .unwrap();
    assert_eq!(names, ["[Segment]", "[Avg Sales]"]);
    assert_eq!(
        rows,
        vec![
            vec![text("s1"), DaxValue::Double(40.0)],
            vec![text("s2"), DaxValue::Double(12.0)],
        ]
    );
    let gate = judge_rows(&sales_capture(), &segment_tooltips(), &rows);
    assert_eq!(gate.outcome, GateOutcome::Fail);
    assert_eq!(
        (gate.compared, gate.matched, gate.mismatches.len()),
        (2, 0, 2)
    );
    assert_eq!(gate.mismatches[0].shown, "20.00");
    assert_eq!(gate.mismatches[0].candidate, "40");
}

#[test]
fn a_tooltip_of_another_kind_is_not_this_totals() {
    // A mark (no `All`) and the corner (every dimension `All`) are not the rows total's.
    let tooltips = [
        tooltip(&[("Segment", "s2"), ("Region", "r1"), ("Avg. Sales", "5.00")]),
        tooltip(&[
            ("Segment", "All"),
            ("Region", "All"),
            ("Avg. Sales", "13.00"),
        ]),
    ];
    let rows = vec![vec![text("s2"), DaxValue::Double(99.0)]];
    let gate = judge_rows(&sales_capture(), &tooltips, &rows);
    assert_eq!(gate.outcome, GateOutcome::NotEvaluable);
    assert_eq!(gate.tooltips, 0);
}

#[test]
fn a_label_the_gate_cannot_read_leaves_the_total_not_evaluable() {
    // An author's tooltip text: the measure under a label of their own.
    let tooltips = [tooltip(&[
        ("Segment", "s2"),
        ("Region", "All"),
        ("Mean takings", "6.00"),
    ])];
    let rows = vec![vec![text("s2"), DaxValue::Double(6.0)]];
    let gate = judge_rows(&sales_capture(), &tooltips, &rows);
    assert_eq!(gate.outcome, GateOutcome::NotEvaluable);
    assert_eq!(gate.unread, ["no total column is labelled `Mean takings`"]);
}

#[test]
fn a_measure_values_total_is_compared_member_by_member() {
    let names_field = "[ds].[:Measure Names]";
    let member = |name: &str, label: &str| MeasureValuesMember {
        name: name.to_owned(),
        label: label.to_owned(),
        instance: id(label),
        source: ResultSource::Measure {
            name: label.to_owned(),
        },
    };
    let members = vec![
        member("[ds].[sum:A:qk]", "a"),
        member("[ds].[avg:B:qk]", "b"),
    ];
    let region = group("Region", "[ds].[none:Region:nk]");
    let measure_names = column(
        "Measure Names",
        names_field,
        ScalarType::String,
        ResultSource::MeasureNames,
    );
    let values = column(
        "Measure Values",
        "[ds].[Multiple Values]",
        ScalarType::Real,
        ResultSource::MeasureValues { members },
    );
    let sheet = query(vec![region.clone(), measure_names.clone(), values.clone()]);
    let total_query = query(vec![measure_names, values]);
    let total = rows_total(&region, &total_query);
    let capture = capture(
        &json!([
            {"fieldName": "Region", "fieldId": "[ds].[none:Region:nk]", "dataType": "string"},
            {"fieldName": "Measure Names", "fieldId": names_field, "dataType": "string"},
            {"fieldName": "Measure Values", "fieldId": "[ds].[Multiple Values]", "dataType": "float"}
        ]),
        &[
            vec![
                cell(&json!("r1"), "r1"),
                cell(&json!("[ds].[sum:A:qk]"), "Count of A"),
                cell(&json!(1.0), "1"),
            ],
            vec![
                cell(&json!("r1"), "r1"),
                cell(&json!("[ds].[avg:B:qk]"), "Avg. B"),
                cell(&json!(0.5), "50%"),
            ],
        ],
    );
    let tooltips = [tooltip(&[
        ("Region", "All"),
        ("Count of A", "3"),
        ("Avg. B", "62.5%"),
    ])];
    let tooltips: Vec<&TooltipSample> = tooltips.iter().collect();
    let names = ["[Measure Names]", "[Measure Values]"];
    let judge_values = |rows: &[Vec<DaxValue>]| {
        judge(
            &capture,
            "default",
            "Sheet",
            &sheet,
            &total,
            &total_query,
            &names,
            rows,
            &tooltips,
        )
    };
    let right = vec![
        vec![text("[ds].[sum:A:qk]"), DaxValue::Int64(3)],
        vec![text("[ds].[avg:B:qk]"), DaxValue::Double(0.625)],
    ];
    let gate = judge_values(&right);
    assert_eq!(gate.outcome, GateOutcome::Pass, "{gate:#?}");
    assert_eq!((gate.compared, gate.matched), (2, 2));
    // The sum of the marks is wrong for the average member only.
    let wrong = vec![
        vec![text("[ds].[sum:A:qk]"), DaxValue::Int64(3)],
        vec![text("[ds].[avg:B:qk]"), DaxValue::Double(1.25)],
    ];
    let gate = judge_values(&wrong);
    assert_eq!(gate.outcome, GateOutcome::Fail);
    assert_eq!(gate.mismatches.len(), 1);
    assert_eq!(gate.mismatches[0].label, "Avg. B");
}
