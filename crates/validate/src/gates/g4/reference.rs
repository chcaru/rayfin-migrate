//! G4a for reference lines and bands. Tableau's visual specification does not describe them, so
//! what the chart declares is compared with the workbook's, through the visual plan; and the
//! values it draws are compared with those computed from the fixture rows by Tableau's rule: an
//! average, median, minimum, maximum or sum of the field over the marks in the table, pane or cell,
//! ignoring nulls.

use std::collections::{BTreeMap, BTreeSet};

use rfm_ir::app::{
    AppParameter, ChartSpec, Fixture, LinePattern, LineStyleSpec, QueryFieldType, QueryModule,
    ReferenceSpec,
};
use rfm_ir::gates::{
    AppNotEvaluable, AppNotEvaluableReason, G4aDisagreement, G4aDisagreementKind, G4aReferenceData,
    GateOutcome,
};
use rfm_ir::plan::{Literal, PlanInput};
use rfm_ir::visual::{FieldUse, ReferenceAggregate, ReferenceLinePlan, ReferenceValue};
use serde_json::Value;

use super::{
    canonical, canonical_date, fixture_rows, iso_from_millis, listed, points_pair, seen_as_written,
    tally,
};

type Row = BTreeMap<String, Value>;

/// Name prefix of the units drawing references (REFERENCE_MARK in the kit).
const REFERENCE_MARK: &str = "rfm_ref_";

/// The references the chart declares, against the workbook's and the assembly input's.
pub(super) fn compare_references(
    sheet: &super::PlannedSheet<'_>,
    query: &QueryModule,
    inputs: &[AppParameter],
    grammar: &Value,
    out: &mut Vec<G4aDisagreement>,
) {
    let fields = Fields(query);
    let planned = planned(sheet, &fields, inputs);
    let drawn: Vec<(String, String)> = numbered(grammar)
        .map(|(name, r)| (name, fields.drawn(r)))
        .collect();
    let mut names: BTreeSet<&str> = planned.iter().map(|(n, _)| n.as_str()).collect();
    names.extend(drawn.iter().map(|(n, _)| n.as_str()));
    let find = |list: &[(String, String)], name: &str| {
        list.iter()
            .find(|(n, _)| n == name)
            .map(|(_, text)| text.clone())
    };
    for name in names {
        let (tableau, rendered) = (find(&planned, name), find(&drawn, name));
        if tableau != rendered {
            out.push(disagreement(name, tableau, rendered));
        }
    }
    let styles = sheet.chart.as_ref().map(styles).unwrap_or_default();
    for (name, reference) in numbered(grammar) {
        if let Some(style) = styles.iter().find(|(n, _)| *n == name).map(|(_, s)| s) {
            let rendered = drawn_style(reference);
            if !style.matches(reference) {
                out.push(disagreement(&name, Some(style.show()), Some(rendered)));
            }
        }
    }
}

fn disagreement(name: &str, tableau: Option<String>, rendered: Option<String>) -> G4aDisagreement {
    G4aDisagreement {
        kind: G4aDisagreementKind::Reference,
        layer: None,
        channel: None,
        reference: Some(name.to_owned()),
        tableau: Some(tableau.unwrap_or_else(|| "none".to_owned())),
        rendered: Some(rendered.unwrap_or_else(|| "none".to_owned())),
    }
}

/// The chart's references, named `line <k>` and `band <k>` in the order it declares each kind.
fn numbered(grammar: &Value) -> impl Iterator<Item = (String, &Value)> {
    let mut count = BTreeMap::<&str, usize>::new();
    grammar["references"]
        .as_array()
        .into_iter()
        .flatten()
        .map(move |r| {
            let kind = r["kind"].as_str().unwrap_or("reference");
            let k = count.entry(kind).or_default();
            *k += 1;
            (format!("{kind} {}", *k - 1), r)
        })
}

/// Field names as the report writes them: Tableau's ids.
struct Fields<'a>(&'a QueryModule);

impl Fields<'_> {
    fn planned(&self, field: &FieldUse) -> String {
        self.0
            .fields
            .iter()
            .find(|f| f.instance == field.instance)
            .map_or_else(|| format!("{}?", field.instance), |f| f.tableau_id.clone())
    }

    fn drawn(&self, reference: &Value) -> String {
        let field = |name: &Value| {
            let name = name.as_str().unwrap_or_default();
            self.0
                .fields
                .iter()
                .find(|f| f.key == name)
                .map_or_else(|| format!("{name}?"), |f| f.tableau_id.clone())
        };
        let values: Vec<String> = reference["values"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|v| match (v["aggregate"].as_str(), v["value"].is_null()) {
                (Some(aggregate), _) => format!("{aggregate}({})", field(&v["field"])),
                (None, false) => canonical(&v["value"]),
                (None, true) => format!("field({})", field(&v["field"])),
            })
            .collect();
        describe(
            reference["axis"]
                .as_str()
                .map_or_else(String::new, |_| field(&reference["axis"])),
            reference["scope"].as_str().unwrap_or_default(),
            &values,
        )
    }
}

fn describe(axis: String, scope: &str, values: &[String]) -> String {
    let at = match values {
        [value] => format!("at {value}"),
        [from, to] => format!("from {from} to {to}"),
        _ => format!("at {}", values.join(", ")),
    };
    format!("on {axis} per {scope} {at}")
}

/// The workbook's references as the plan holds them; two paired lines are one band, the first
/// in document order its `from`. A value at a number or date parameter, or at its average,
/// minimum, maximum or median, is the parameter's value in the saved state when Tableau opens on
/// that value: Tableau draws it there.
fn planned(
    sheet: &super::PlannedSheet<'_>,
    fields: &Fields<'_>,
    inputs: &[AppParameter],
) -> Vec<(String, String)> {
    let lines = &sheet.plan.reference_lines;
    let value = |v: &ReferenceValue| {
        let at_parameter = match v {
            ReferenceValue::Parameter { field } => Some(field),
            ReferenceValue::Aggregate { function, field } => matches!(
                function,
                ReferenceAggregate::Average
                    | ReferenceAggregate::Median
                    | ReferenceAggregate::Min
                    | ReferenceAggregate::Max
            )
            .then_some(field),
            ReferenceValue::Constant { .. } => None,
        };
        at_parameter
            .and_then(|field| parameter_value(inputs, field))
            .unwrap_or_else(|| written(v, fields))
    };
    let describe_line = |line: &ReferenceLinePlan, values: &[String]| {
        let axis = line
            .axis
            .as_ref()
            .map_or_else(|| "?".to_owned(), |a| fields.planned(a));
        let scope = serde_json::to_value(line.scope).unwrap_or_default();
        describe(axis, scope.as_str().unwrap_or_default(), values)
    };
    let (mut out, mut edges) = (Vec::new(), BTreeSet::new());
    let (mut line_count, mut band_count) = (0, 0);
    for line in lines {
        if edges.contains(&line.id) {
            continue;
        }
        let partner = line
            .band_with
            .as_ref()
            .and_then(|other| lines.iter().find(|l| &l.id == other && l.id != line.id));
        if let Some(to) = partner {
            edges.insert(to.id.clone());
            let text = describe_line(line, &[value(&line.value), value(&to.value)]);
            out.push((format!("band {band_count}"), text));
            band_count += 1;
        } else {
            out.push((
                format!("line {line_count}"),
                describe_line(line, &[value(&line.value)]),
            ));
            line_count += 1;
        }
    }
    out
}

/// The saved value of `field` when it is a number or date parameter, as the report writes values.
/// None when Tableau may open on another value: a field's value when the workbook opens, or a
/// saved value outside the domain.
fn parameter_value(inputs: &[AppParameter], field: &FieldUse) -> Option<String> {
    let default = inputs.iter().find_map(|i| match &i.input {
        PlanInput::Parameter {
            parameter,
            default,
            unread,
            ..
        } if *parameter == field.field => Some((default, unread)),
        _ => None,
    });
    let (default, unread) = default?;
    if unread.iter().any(|u| {
        matches!(
            u.construct.as_str(),
            "parameter:fieldDefault" | "parameter:default"
        )
    }) {
        return None;
    }
    let value = match default {
        Literal::Integer { value } => Value::from(*value),
        Literal::Real { value } => {
            Value::Number(serde_json::Number::from_f64(value.parse().ok()?)?)
        }
        Literal::Date { value } | Literal::DateTime { value } => Value::String(value.clone()),
        _ => return None,
    };
    Some(canonical(&value))
}

/// A value as the plan writes it.
fn written(v: &ReferenceValue, fields: &Fields<'_>) -> String {
    match v {
        ReferenceValue::Constant { value } => value
            .trim()
            .parse::<f64>()
            .ok()
            .and_then(serde_json::Number::from_f64)
            .map_or_else(|| value.clone(), |n| canonical(&Value::Number(n))),
        ReferenceValue::Parameter { field } => format!("parameter({})", fields.planned(field)),
        ReferenceValue::Aggregate { function, field } => {
            let function = match function {
                ReferenceAggregate::Average => "average",
                ReferenceAggregate::Median => "median",
                ReferenceAggregate::Min => "minimum",
                ReferenceAggregate::Max => "maximum",
                ReferenceAggregate::Sum => "sum",
                ReferenceAggregate::Total => "total",
            };
            format!("{function}({})", fields.planned(field))
        }
    }
}

/// The line and fill the assembly input asks for; what it leaves unset is not compared.
#[derive(Debug, Default)]
struct Style {
    stroke: Option<LineStyleSpec>,
    fill: Option<(Option<String>, Option<f64>)>,
}

fn styles(chart: &ChartSpec) -> Vec<(String, Style)> {
    let (mut lines, mut bands) = (0, 0);
    chart
        .references
        .iter()
        .map(|r| match r {
            ReferenceSpec::Line { line, .. } => {
                lines += 1;
                let style = Style {
                    stroke: Some(line.clone()),
                    fill: None,
                };
                (format!("line {}", lines - 1), style)
            }
            ReferenceSpec::Band {
                fill,
                fill_opacity,
                edges,
                ..
            } => {
                bands += 1;
                let style = Style {
                    stroke: edges.clone(),
                    fill: Some((fill.clone(), *fill_opacity)),
                };
                (format!("band {}", bands - 1), style)
            }
        })
        .collect()
}

impl Style {
    fn matches(&self, drawn: &Value) -> bool {
        let stroke = &drawn["stroke"];
        let stroke_ok = match (&self.stroke, self.fill.is_some()) {
            (None, true) => stroke.is_null(),
            (None, false) => true,
            (Some(spec), _) => {
                stroke.is_object()
                    && spec
                        .color
                        .as_ref()
                        .is_none_or(|c| same_color(c, &stroke["color"]))
                    && spec
                        .opacity
                        .is_none_or(|o| same_number(o, &stroke["opacity"]))
                    && spec.width.is_none_or(|w| same_number(w, &stroke["width"]))
                    && stroke["pattern"] == pattern_name(spec.pattern)
            }
        };
        let fill_ok = self.fill.as_ref().is_none_or(|(color, opacity)| {
            let fill = &drawn["fill"];
            fill.is_object()
                && color.as_ref().is_none_or(|c| same_color(c, &fill["color"]))
                && opacity.is_none_or(|o| same_number(o, &fill["opacity"]))
        });
        stroke_ok && fill_ok
    }

    fn show(&self) -> String {
        let mut parts = Vec::new();
        if let Some(s) = &self.stroke {
            let mut line = vec![format!("line {}", pattern_name(s.pattern))];
            line.extend(s.color.clone());
            line.extend(s.width.map(|w| format!("width {w}")));
            line.extend(s.opacity.map(|o| format!("opacity {o}")));
            parts.push(line.join(" "));
        } else if self.fill.is_some() {
            parts.push("no edges".to_owned());
        }
        if let Some((color, opacity)) = &self.fill {
            let mut fill = vec!["fill".to_owned()];
            fill.extend(color.clone());
            fill.extend(opacity.map(|o| format!("opacity {o}")));
            parts.push(fill.join(" "));
        }
        parts.join(", ")
    }
}

fn drawn_style(drawn: &Value) -> String {
    let mut parts = Vec::new();
    let stroke = &drawn["stroke"];
    if stroke.is_object() {
        parts.push(format!(
            "line {} {} width {} opacity {}",
            stroke["pattern"].as_str().unwrap_or("?"),
            stroke["color"].as_str().unwrap_or("?"),
            stroke["width"],
            stroke["opacity"]
        ));
    } else if drawn["kind"] == "band" {
        parts.push("no edges".to_owned());
    }
    let fill = &drawn["fill"];
    if fill.is_object() {
        parts.push(format!(
            "fill {} opacity {}",
            fill["color"].as_str().unwrap_or("?"),
            fill["opacity"]
        ));
    }
    parts.join(", ")
}

fn pattern_name(pattern: Option<LinePattern>) -> &'static str {
    match pattern {
        None | Some(LinePattern::Solid) => "solid",
        Some(LinePattern::Dashed) => "dashed",
        Some(LinePattern::Dotted) => "dotted",
    }
}

fn same_color(expected: &str, drawn: &Value) -> bool {
    drawn
        .as_str()
        .is_some_and(|d| d.eq_ignore_ascii_case(expected))
}

fn same_number(expected: f64, drawn: &Value) -> bool {
    drawn.as_f64().is_some_and(|d| (d - expected).abs() < 1e-9)
}

// ---- values --------------------------------------------------------------------------------------

/// The values each reference is drawn at, compared with those computed from the fixture rows.
pub(super) fn reference_data(
    fixture: &Fixture,
    query: &QueryModule,
    sheet: &super::PlannedSheet<'_>,
    chart: &Value,
    titles: &BTreeMap<String, String>,
) -> Vec<G4aReferenceData> {
    let grammar = &chart["grammar"];
    let rows = fixture_rows(fixture, query, sheet, titles);
    let (outer, all) = pane_fields(grammar);
    let unseen = unseen_as_written(sheet);
    numbered(grammar)
        .map(|(name, reference)| {
            let scope = reference["scope"].as_str().unwrap_or_default();
            let keys = if scope == "cell" { &all } else { &outer };
            let values: Vec<RefValue> = reference["values"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|v| RefValue::read(v, query))
                .collect();
            compare_reference(ReferenceCheck {
                transparent_as_written: unseen.contains(&name),
                name,
                mark: reference["mark"].as_str().unwrap_or_default(),
                table: scope == "table",
                keys,
                values: &values,
                fixture,
                query,
                rows: &rows,
                chart,
            })
        })
        .collect()
}

/// The discrete fields that split the chart into panes (each shelf's discrete fields, but the
/// innermost one of a shelf without a continuous field, which bands a pane into cells), and all
/// its discrete fields (the cells), as the kit splits them.
fn pane_fields(grammar: &Value) -> (Vec<String>, Vec<String>) {
    let (mut outer, mut all) = (Vec::new(), Vec::new());
    for shelf in ["rows", "columns"] {
        let items: Vec<&Value> = grammar[shelf].as_array().into_iter().flatten().collect();
        let discrete: Vec<String> = items
            .iter()
            .filter(|f| f["kind"] == "discrete")
            .filter_map(|f| f["field"].as_str().map(str::to_owned))
            .collect();
        let banded = !items.iter().any(|f| f["kind"] == "continuous");
        let facets = if banded {
            discrete.len().saturating_sub(1)
        } else {
            discrete.len()
        };
        outer.extend(discrete[..facets].iter().cloned());
        all.extend(discrete);
    }
    (outer, all)
}

/// One of a reference's values, as the chart declares it.
enum RefValue {
    Constant(Value),
    /// A field's aggregate over the scope; a field the query computed is its minimum.
    Computed {
        aggregate: String,
        field: String,
        date: bool,
    },
}

impl RefValue {
    fn read(value: &Value, query: &QueryModule) -> Self {
        let field = value["field"].as_str().unwrap_or_default().to_owned();
        if value["field"].is_null() {
            return Self::Constant(value["value"].clone());
        }
        let date = query
            .fields
            .iter()
            .any(|f| f.key == field && f.value_type == QueryFieldType::Date);
        let aggregate = value["aggregate"].as_str().unwrap_or("minimum").to_owned();
        Self::Computed {
            aggregate,
            field,
            date,
        }
    }

    /// A field of dates, or a constant date (a parameter's, which the grammar holds as an instant
    /// and writes as ISO 8601 text).
    fn is_date(&self) -> bool {
        match self {
            Self::Computed { date, .. } => *date,
            Self::Constant(Value::String(text)) => canonical_date(text).is_some(),
            Self::Constant(_) => false,
        }
    }
}

struct ReferenceCheck<'a> {
    name: String,
    mark: &'a str,
    table: bool,
    keys: &'a [String],
    values: &'a [RefValue],
    fixture: &'a Fixture,
    query: &'a QueryModule,
    rows: &'a [Row],
    chart: &'a Value,
    /// The workbook draws the line where no viewer sees it ([`unseen_as_written`]).
    transparent_as_written: bool,
}

/// The reference lines (named as [`planned`] names them) that the workbook itself draws where no
/// viewer sees them: line visibility off, or a stroke colour whose alpha is 0. Tableau's line is
/// as unseen as a transparent one in the app, so a transparent unit of it is drawn as written.
/// Bands are not listed.
fn unseen_as_written(sheet: &super::PlannedSheet<'_>) -> BTreeSet<String> {
    let lines = &sheet.plan.reference_lines;
    let mut edges = BTreeSet::new();
    let mut out = BTreeSet::new();
    let mut line_count = 0;
    for line in lines {
        if edges.contains(&line.id) {
            continue;
        }
        if let Some(to) = line
            .band_with
            .as_ref()
            .and_then(|other| lines.iter().find(|l| &l.id == other && l.id != line.id))
        {
            edges.insert(to.id.clone());
            continue;
        }
        let style = &line.style;
        if style.line_visible == Some(false)
            || style.stroke_color.as_deref().is_some_and(transparent_color)
        {
            out.insert(format!("line {line_count}"));
        }
        line_count += 1;
    }
    out
}

/// A colour written `#rrggbbaa` with alpha 0.
fn transparent_color(color: &str) -> bool {
    let hex = color.trim().trim_start_matches('#');
    hex.len() == 8 && hex.get(6..).is_some_and(|a| a == "00")
}

fn compare_reference(check: ReferenceCheck<'_>) -> G4aReferenceData {
    let value_names: Vec<String> = match check.values.len() {
        1 => vec!["value".to_owned()],
        _ => vec!["from".to_owned(), "to".to_owned()],
    };
    let mut out = G4aReferenceData {
        reference: check.name.clone(),
        outcome: GateOutcome::NotEvaluable,
        not_evaluable: None,
        fields: check.keys.iter().cloned().chain(value_names).collect(),
        expected: 0,
        rendered: 0,
        missing: Vec::new(),
        extra: Vec::new(),
    };
    let needed = check
        .keys
        .iter()
        .chain(check.values.iter().filter_map(|v| match v {
            RefValue::Computed { field, .. } => Some(field),
            RefValue::Constant(_) => None,
        }));
    let unknown: Vec<&str> = needed
        .filter(|name| {
            check
                .query
                .fields
                .iter()
                .find(|f| &f.key == *name)
                .is_none_or(|f| !check.fixture.knows(&f.column))
        })
        .map(String::as_str)
        .collect();
    if !unknown.is_empty() {
        out.not_evaluable = Some(AppNotEvaluable {
            reason: AppNotEvaluableReason::DataNotCaptured,
            message: format!(
                "the values of {} were not compared: the capture does not hold Tableau's values of {}",
                check.name,
                unknown.join(", ")
            ),
        });
        return out;
    }

    let key_fields: Vec<&str> = check.keys.iter().map(String::as_str).collect();
    let mut groups: BTreeMap<String, (Vec<Value>, Vec<&Row>)> = BTreeMap::new();
    for row in check.rows {
        let key = super::project(row, &key_fields);
        let id = key.iter().map(canonical).collect::<Vec<_>>().join("\u{1f}");
        groups
            .entry(id)
            .or_insert_with(|| (key, Vec::new()))
            .1
            .push(row);
    }
    let all: Vec<&Row> = check.rows.iter().collect();
    let mut counts: BTreeMap<String, (Vec<Value>, i64)> = BTreeMap::new();
    for (key, rows) in groups.values() {
        let scope = if check.table { &all } else { rows };
        let computed: Option<Vec<Value>> = check
            .values
            .iter()
            .map(|v| match v {
                RefValue::Constant(value) if v.is_date() => Some(as_date(value)),
                RefValue::Constant(value) => Some(value.clone()),
                RefValue::Computed {
                    aggregate,
                    field,
                    date,
                } => aggregate_rows(scope, field, aggregate, *date),
            })
            .collect();
        // A value Tableau cannot compute (no non-null mark in scope) is not drawn.
        if let Some(values) = computed {
            tally(&mut counts, key.iter().cloned().chain(values).collect(), 1);
            out.expected += 1;
        }
    }

    let prefix = format!("{}_", check.mark);
    let mut drawn: BTreeMap<String, (Vec<Value>, Vec<Option<Bounds>>)> = BTreeMap::new();
    for layer in check.chart["layers"].as_array().into_iter().flatten() {
        let name = layer["name"].as_str().unwrap_or_default();
        let is_value_unit = check.mark.starts_with(REFERENCE_MARK)
            && name.strip_prefix(&prefix).is_some_and(|rest| {
                rest.strip_suffix("_marks")
                    .is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
            });
        if !is_value_unit {
            continue;
        }
        // A unit a viewer cannot see is not drawn, unless the workbook's line is transparent too.
        for item in layer["items"]
            .as_array()
            .map(|items| seen_as_written(items, check.transparent_as_written))
            .into_iter()
            .flatten()
        {
            let Some(datum) = item["datum"].as_object() else {
                continue;
            };
            let values: Vec<Value> = check
                .values
                .iter()
                .enumerate()
                .map(|(i, v)| {
                    let drawn = datum
                        .get(&format!("__{}_{i}", check.mark))
                        .cloned()
                        .unwrap_or(Value::Null);
                    if v.is_date() { as_date(&drawn) } else { drawn }
                })
                .collect();
            if values.iter().any(Value::is_null) {
                continue;
            }
            let point: Vec<Value> = key_fields
                .iter()
                .map(|k| datum.get(*k).cloned().unwrap_or(Value::Null))
                .chain(values)
                .collect();
            let id = point
                .iter()
                .map(canonical)
                .collect::<Vec<_>>()
                .join("\u{1f}");
            drawn
                .entry(id)
                .or_insert_with(|| (point, Vec::new()))
                .1
                .push(Bounds::read(&item["bounds"]));
        }
    }
    // Under nested headers a pane spans several facet cells, and its line is drawn as one piece per
    // cell; pieces that continue one another are one line, as Tableau draws it.
    for (point, pieces) in drawn.into_values() {
        let lines = lines_of(&pieces);
        out.rendered += u64::try_from(lines).unwrap_or(u64::MAX);
        tally(
            &mut counts,
            point,
            -i64::try_from(lines).unwrap_or(i64::MAX),
        );
    }

    // A value that does not depend on the pane (a constant, or one computed over the table) is
    // drawn in every pane, also in one the rows do not reach (an empty header); such a pane is
    // tolerated once, at that value.
    let uniform: Option<Vec<String>> = check
        .values
        .iter()
        .map(|v| match v {
            RefValue::Constant(value) => Some(canonical(value)),
            RefValue::Computed {
                aggregate,
                field,
                date,
            } if check.table => {
                aggregate_rows(&all, field, aggregate, *date).map(|v| canonical(&v))
            }
            RefValue::Computed { .. } => None,
        })
        .collect();
    if let Some(uniform) = uniform {
        counts.retain(|_, (point, n)| {
            let (key, values) = point.split_at(key_fields.len());
            let tolerated = *n == -1
                && !groups
                    .contains_key(&key.iter().map(canonical).collect::<Vec<_>>().join("\u{1f}"))
                && values.iter().map(canonical).eq(uniform.iter().cloned());
            !tolerated
        });
    }
    // One line per pane is expected, so what is left over holds the values themselves; they are
    // compared as the points are, on a rounding edge too.
    let left = |side: i64| -> Vec<Vec<Value>> {
        let of = counts.values().filter(|(_, n)| *n == side);
        of.map(|(point, _)| point.clone()).collect()
    };
    let measures: Vec<bool> = (0..key_fields.len() + check.values.len())
        .map(|i| i >= key_fields.len())
        .collect();
    if counts.values().all(|(_, n)| n.abs() <= 1) && points_pair(&left(1), &left(-1), &measures) {
        counts.clear();
    }
    out.missing = listed(&counts, |n| n > 0);
    out.extra = listed(&counts, |n| n < 0);
    out.outcome = if counts.values().all(|(_, n)| *n == 0) {
        GateOutcome::Pass
    } else {
        GateOutcome::Fail
    };
    out
}

/// An item's rectangle as the probe reports it (`ProbeRect`), as its extent along x and along y.
#[derive(Clone, Copy)]
struct Bounds {
    x: (f64, f64),
    y: (f64, f64),
}

impl Bounds {
    fn read(value: &Value) -> Option<Self> {
        let n = |k: &str| value[k].as_f64();
        let (x, y, w, h) = (n("x")?, n("y")?, n("width")?, n("height")?);
        Some(Self {
            x: (x, x + w),
            y: (y, y + h),
        })
    }

    /// Whether `other` continues this piece: the same extent across, and end to end along the line,
    /// touching or overlapping by no more than the stroke (a rule's rectangle includes its half-width
    /// at each end). A piece drawn twice in one place overlaps itself wholly, and stays two.
    fn continues(&self, other: &Self) -> bool {
        const PX: f64 = 1.0;
        let same =
            |a: (f64, f64), b: (f64, f64)| (a.0 - b.0).abs() <= PX && (a.1 - b.1).abs() <= PX;
        let end_to_end = |a: (f64, f64), b: (f64, f64), stroke: f64| {
            let gap = a.0.max(b.0) - a.1.min(b.1);
            let shorter = (a.1 - a.0).min(b.1 - b.0);
            gap <= PX && -gap <= stroke + PX && -gap < shorter / 2.0
        };
        (same(self.x, other.x) && end_to_end(self.y, other.y, self.x.1 - self.x.0))
            || (same(self.y, other.y) && end_to_end(self.x, other.x, self.y.1 - self.y.0))
    }
}

/// How many lines the pieces drawn at one point make: pieces that continue one another, transitively,
/// are one line. A piece without a rectangle is a line of its own.
fn lines_of(pieces: &[Option<Bounds>]) -> usize {
    let mut root: Vec<usize> = (0..pieces.len()).collect();
    fn find(root: &mut [usize], i: usize) -> usize {
        let mut i = i;
        while root[i] != i {
            root[i] = root[root[i]];
            i = root[i];
        }
        i
    }
    for i in 0..pieces.len() {
        for j in i + 1..pieces.len() {
            if let (Some(a), Some(b)) = (pieces[i], pieces[j])
                && a.continues(&b)
            {
                let (ri, rj) = (find(&mut root, i), find(&mut root, j));
                root[ri] = rj;
            }
        }
    }
    (0..pieces.len())
        .filter(|&i| find(&mut root, i) == i)
        .count()
}

/// `aggregate` of a field over rows, ignoring nulls; `None` when no row has a value. Dates are
/// aggregated as instants and returned as ISO 8601 text.
fn aggregate_rows(rows: &[&Row], field: &str, aggregate: &str, date: bool) -> Option<Value> {
    let xs: Vec<f64> = rows
        .iter()
        .filter_map(|r| r.get(field))
        .filter_map(|v| {
            if date {
                v.as_str().and_then(canonical_date).and_then(|d| millis(&d))
            } else {
                v.as_f64()
            }
        })
        .filter(|x| x.is_finite())
        .collect();
    if xs.is_empty() {
        return None;
    }
    let total: f64 = xs.iter().sum();
    #[allow(clippy::cast_precision_loss, reason = "a row count is far below 2^52")]
    let x = match aggregate {
        "average" => total / xs.len() as f64,
        "sum" => total,
        "median" => {
            let mut sorted = xs.clone();
            sorted.sort_by(f64::total_cmp);
            let mid = sorted.len() / 2;
            if sorted.len() % 2 == 1 {
                sorted[mid]
            } else {
                f64::midpoint(sorted[mid - 1], sorted[mid])
            }
        }
        "minimum" => xs.iter().copied().fold(f64::INFINITY, f64::min),
        "maximum" => xs.iter().copied().fold(f64::NEG_INFINITY, f64::max),
        _ => return None,
    };
    if date {
        iso_from_millis(x).map(Value::String)
    } else {
        serde_json::Number::from_f64(x).map(Value::Number)
    }
}

/// A drawn date value (an instant in milliseconds, or ISO 8601 text) as ISO 8601 text.
fn as_date(value: &Value) -> Value {
    match value {
        Value::Number(n) => n
            .as_f64()
            .and_then(iso_from_millis)
            .map_or(Value::Null, Value::String),
        Value::String(s) => canonical_date(s).map_or(Value::Null, Value::String),
        _ => Value::Null,
    }
}

/// Milliseconds since the epoch of canonical ISO 8601 text (`YYYY-MM-DDTHH:MM:SS[.fff]`, UTC).
fn millis(iso: &str) -> Option<f64> {
    let number = |range: std::ops::Range<usize>| iso.get(range)?.parse::<i64>().ok();
    let (year, month, day) = (number(0..4)?, number(5..7)?, number(8..10)?);
    let (hour, minute, second) = (number(11..13)?, number(14..16)?, number(17..19)?);
    let milli = match iso.get(19..) {
        None | Some("") => 0,
        Some(fraction) => {
            let digits = fraction.strip_prefix('.')?;
            if digits.is_empty() || digits.len() > 3 || !digits.chars().all(|c| c.is_ascii_digit())
            {
                return None;
            }
            format!("{digits:0<3}").parse::<i64>().ok()?
        }
    };
    // A civil date to days since the epoch (H. Hinnant's algorithm), the inverse of
    // `iso_from_millis`.
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    let ms = days * 86_400_000 + hour * 3_600_000 + minute * 60_000 + second * 1000 + milli;
    #[allow(clippy::cast_precision_loss, reason = "instants are far below 2^52 ms")]
    Some(ms as f64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn millis_inverts_iso_from_millis() {
        for iso in [
            "1970-01-01T00:00:00",
            "2024-02-29T13:45:07.250",
            "1899-12-31T00:00:00",
            "2000-03-01T00:00:00",
        ] {
            let ms = millis(iso).unwrap();
            assert_eq!(iso_from_millis(ms).as_deref(), Some(iso), "{iso}");
        }
        assert_eq!(millis("1970-01-02T00:00:00"), Some(86_400_000.0));
        assert_eq!(millis("2024-01-01"), None);
    }

    #[test]
    fn a_median_of_an_even_count_is_the_mean_of_the_middle_two() {
        let rows: Vec<Row> = [Some(1.0), Some(20.0), None, Some(2.0), Some(10.0)]
            .into_iter()
            .map(|v| Row::from_iter([("x".to_owned(), v.map_or(Value::Null, |v| v.into()))]))
            .collect();
        let refs: Vec<&Row> = rows.iter().collect();
        let median = |rows: &[&Row]| aggregate_rows(rows, "x", "median", false);
        assert_eq!(median(&refs), Some(6.0.into()));
        assert_eq!(median(&refs[..2]), Some(10.5.into()));
        assert_eq!(median(&refs[..1]), Some(1.0.into()));
    }
}
