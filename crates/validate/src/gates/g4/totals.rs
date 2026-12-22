//! G4a for grand totals. A total is drawn from a query of its own, whose fixture rows are the
//! total cells Tableau drew, each the number it shows at the precision shown; the points the
//! total's marks carry are compared with them. A drawn number agrees with a shown one within half
//! a unit of the shown number's last nonzero digit, so a total drawn from the model's full
//! precision agrees with the rounded number Tableau wrote.
//!
//! A chart that draws part of its rows draws its totals as the kit's `totalRows` does: a total
//! taken across a field on rows only in the window that holds the last row, any other total only
//! for the row headers in view. The page is read on load, so the totals expected are those of the
//! rows the chart must draw then, by the same reference as its other points.

use std::collections::{BTreeMap, BTreeSet};

use rfm_ir::app::{AppInput, Fixture, QueryFieldRole, QueryModule, SheetModule, SheetTotal};
use rfm_ir::gates::{AppNotEvaluable, AppNotEvaluableReason, G4aTotalData, GateOutcome, RowWindow};
use serde_json::Value;

use super::{
    LISTED_POINTS, MEASURE_NAMES, MEASURE_VALUES, PlannedSheet, canonical, fixture_rows, hidden,
    is_continuous, rfm_layer_prefix, window_rows,
};

type Row = BTreeMap<String, Value>;

/// The member a total's row holds in each field it is taken across (TOTAL_MEMBER in the kit).
pub(super) const TOTAL_MEMBER: &str = "__rfm_total__";

/// The rows Tableau puts in view on load, as totals are judged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum TotalWindow {
    /// The row header keys and captured column positions in view, with the window's counts.
    Known {
        fields: Vec<String>,
        headers: BTreeSet<Vec<String>>,
        keys_captured: bool,
        column_rows: Vec<Row>,
        windowed: bool,
        last: bool,
        shown: usize,
        total: usize,
    },
    /// Why the rows in view are not known: the same reason the chart's points are not compared.
    Unknown(String),
}

/// The chart's row headers from the detail fixture, limited to its window when it has one.
pub(super) fn total_window(
    input: &AppInput,
    fixture: &Fixture,
    query: &QueryModule,
    sheet: &PlannedSheet<'_>,
    chart: &Value,
    titles: &BTreeMap<String, String>,
) -> Option<TotalWindow> {
    if sheet.totals.is_empty() {
        return None;
    }
    let window: Option<RowWindow> = serde_json::from_value(chart["window"].clone()).ok()?;
    let grammar = &chart["grammar"];
    let rows = fixture_rows(fixture, query, sheet, titles);
    let fields: Vec<String> = grammar["rows"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|f| !is_continuous(f))
        .filter_map(|f| f["field"].as_str().map(str::to_owned))
        .collect();
    let names = sheet
        .chart
        .as_ref()
        .and_then(|c| c.measure_values.as_ref())
        .map(|mv| mv.names.as_str());
    let captured = |key: &str| {
        let source = if key == MEASURE_NAMES {
            names.unwrap_or(key)
        } else {
            key
        };
        query.fields.iter().any(|f| {
            f.key == source
                && fixture.columns.contains(&f.column)
                && fixture.knows(&f.column)
                && fixture.unjudged_rows(&f.column).is_empty()
        })
    };
    let keys_captured = fields.iter().all(|key| captured(key));
    let columns: Vec<&str> = grammar["columns"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|f| !is_continuous(f))
        .filter_map(|f| f["field"].as_str())
        .filter(|key| {
            sheet
                .totals
                .iter()
                .any(|total| !total.across.iter().any(|a| a == key))
        })
        .filter(|key| captured(key))
        .collect();
    // The data check reports the window's own disagreements; here only the rows in view count.
    let mut reported = Vec::new();
    let keep = window
        .map(|window| window_rows(input, sheet, query, grammar, window, &rows, &mut reported))
        .transpose();
    Some(match keep {
        Err(why) => TotalWindow::Unknown(why),
        Ok(keep) => {
            let header = |row: &Row| header_key(row, &fields);
            let all: BTreeSet<Vec<String>> = rows.iter().map(header).collect();
            let total = all.len();
            let headers = keep.as_ref().map_or_else(
                || all,
                |keep| {
                    rows.iter()
                        .zip(keep)
                        .filter(|(_, k)| **k)
                        .map(|(row, _)| header(row))
                        .collect()
                },
            );
            let column_rows = if columns.is_empty() {
                Vec::new()
            } else {
                rows.into_iter()
                    .enumerate()
                    .filter(|(i, _)| keep.as_ref().is_none_or(|keep| keep[*i]))
                    .map(|(_, mut row)| {
                        row.retain(|key, _| columns.contains(&key.as_str()));
                        row
                    })
                    .collect()
            };
            TotalWindow::Known {
                last: keep.as_ref().is_none_or(|keep| keep.iter().all(|k| *k)),
                shown: headers.len(),
                total,
                fields,
                headers,
                keys_captured,
                column_rows,
                windowed: keep.is_some(),
            }
        }
    })
}

fn header_key(row: &Row, fields: &[String]) -> Vec<String> {
    fields
        .iter()
        .map(|f| row.get(f).map(canonical).unwrap_or_default())
        .collect()
}

fn captured_header_key(row: &Row, fields: &[impl AsRef<str>]) -> Option<Vec<String>> {
    fields
        .iter()
        .map(|f| {
            let f = f.as_ref();
            row.get(f)
                .filter(|v| f != MEASURE_NAMES || !v.is_null())
                .map(canonical)
        })
        .collect()
}

/// The rows each of the sheet's totals is drawn from, layer by layer, against its fixture, within
/// `window` when the chart draws part of its rows. A blank is left out only when its row and
/// remaining discrete column position are known in view. A number Tableau shows is still expected.
pub(super) fn total_data(
    input: &AppInput,
    sheet: &SheetModule,
    chart: &Value,
    plan_layers: &[u32],
    titles: &BTreeMap<String, String>,
    window: Option<&TotalWindow>,
) -> Vec<G4aTotalData> {
    let grammar = &chart["grammar"];
    let across_any: Vec<&str> = {
        let mut keys: Vec<&str> = Vec::new();
        for key in sheet.totals.iter().flat_map(|t| &t.across) {
            if !keys.contains(&key.as_str()) {
                keys.push(key);
            }
        }
        keys
    };
    let shelf_fields: Vec<&str> = ["rows", "columns"]
        .iter()
        .flat_map(|shelf| grammar[*shelf].as_array().into_iter().flatten())
        .filter(|f| !is_continuous(f))
        .filter_map(|f| f["field"].as_str())
        .collect();
    let column_fields: Option<Vec<&str>> = grammar["columns"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|f| !is_continuous(f))
        .map(|f| f["field"].as_str())
        .collect();
    let layer_count = grammar["layers"].as_array().map_or(0, Vec::len);
    let folded_measure = sheet
        .chart
        .as_ref()
        .and_then(|c| c.measure_values.as_ref())
        .and_then(|mv| mv.values.as_deref());
    let mut out = Vec::new();
    for total in &sheet.totals {
        let fixture = match input.fixture(&total.query.name) {
            None => Err(AppNotEvaluable {
                reason: AppNotEvaluableReason::NoReference,
                message: format!(
                    "the {} total was not judged: the assembly input has no fixture for its query {}",
                    kind_name(total),
                    total.query.name
                ),
            }),
            Some(Fixture {
                missing: Some(missing),
                ..
            }) => Err(AppNotEvaluable {
                reason: AppNotEvaluableReason::DataNotCaptured,
                message: format!(
                    "the {} total was not judged: Tableau's total cells are not known ({}: {})",
                    kind_name(total),
                    missing.reason,
                    missing.message
                ),
            }),
            Some(fixture) => match window {
                Some(TotalWindow::Unknown(why)) => Err(AppNotEvaluable {
                    reason: AppNotEvaluableReason::DataNotCaptured,
                    message: format!(
                        "the {} total was not judged: the chart draws part of its rows and {why}",
                        kind_name(total)
                    ),
                }),
                _ => Ok(fixture),
            },
        };
        let mut below = None;
        let mut rows: Vec<Row> = match &fixture {
            Ok(fixture) => fixture_rows(fixture, &total.query, sheet, titles)
                .into_iter()
                .map(|mut row| {
                    for key in &total.across {
                        row.insert(key.clone(), Value::String(TOTAL_MEMBER.to_owned()));
                    }
                    row
                })
                .collect(),
            Err(_) => Vec::new(),
        };
        if let Some(TotalWindow::Known {
            fields,
            headers,
            last,
            shown,
            total: of,
            windowed: true,
            ..
        }) = window
        {
            if total.across.iter().any(|a| fields.contains(a)) {
                if !*last {
                    rows.clear();
                    below = Some(AppNotEvaluable {
                        reason: AppNotEvaluableReason::DataNotCaptured,
                        message: format!(
                            "the {} total was not judged: it is drawn below the last row, and the \
                             chart shows {shown} of its {of} row headers when the page is read",
                            kind_name(total)
                        ),
                    });
                }
            } else {
                rows.retain(|row| headers.contains(&header_key(row, fields)));
            }
        }
        let mut measures = total
            .query
            .fields
            .iter()
            .filter(|f| f.role == QueryFieldRole::Measure);
        let measure = measures.next().filter(|_| measures.next().is_none());
        let confirmed = match (window, &column_fields) {
            (
                Some(TotalWindow::Known {
                    fields,
                    headers,
                    keys_captured,
                    column_rows,
                    ..
                }),
                Some(columns),
            ) if fixture.is_ok()
                && below.is_none()
                && grammar["rows"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .all(|f| f["field"].is_string() && !is_continuous(f)) =>
            {
                // A reference mark proves its total row exists. A detail row can only prove the
                // rows of a total taken across fields off the row shelf.
                let ordinary = (*keys_captured && !total.across.iter().any(|a| fields.contains(a)))
                    .then_some(headers);
                let shown_rows: BTreeSet<_> = rows
                    .iter()
                    .filter_map(|row| captured_header_key(row, fields))
                    .collect();
                let columns: Vec<_> = columns
                    .iter()
                    .copied()
                    .filter(|key| !total.across.iter().any(|a| a == key))
                    .collect();
                let shown_columns: BTreeSet<_> = if columns.is_empty() {
                    BTreeSet::new()
                } else {
                    rows.iter()
                        .chain(column_rows)
                        .filter_map(|row| captured_header_key(row, &columns))
                        .collect()
                };
                Some((fields, ordinary, shown_rows, columns, shown_columns))
            }
            _ => None,
        };
        let cell_confirmed = |row: &Row| {
            confirmed.as_ref().is_some_and(
                |(fields, ordinary, shown_rows, columns, shown_columns)| {
                    captured_header_key(row, fields).is_some_and(|key| {
                        shown_rows.contains(&key) || ordinary.is_some_and(|h| h.contains(&key))
                    }) && (columns.is_empty()
                        || captured_header_key(row, columns)
                            .is_some_and(|key| shown_columns.contains(&key)))
                },
            )
        };
        for (j, &card) in plan_layers.iter().enumerate().take(layer_count) {
            let pane_marks: Vec<&Value> = grammar["panes"]
                .as_array()
                .into_iter()
                .flatten()
                .flat_map(|pane| pane["marks"].as_array().into_iter().flatten())
                .filter(|mark| mark["layer"].as_u64() == u64::try_from(j).ok())
                .collect();
            if pane_marks.is_empty() {
                continue;
            }
            let mut fields: Vec<&str> = Vec::new();
            for name in shelf_fields.iter().copied().chain(
                pane_marks
                    .iter()
                    .flat_map(|m| m["encodings"].as_array().into_iter().flatten())
                    .filter_map(|b| b["field"].as_str()),
            ) {
                if !fields.contains(&name) {
                    fields.push(name);
                }
            }
            let compared_measure = measure
                .map(|f| f.key.as_str())
                .and_then(|key| {
                    if fields.contains(&key) {
                        Some(key)
                    } else if folded_measure == Some(key) && fields.contains(&MEASURE_VALUES) {
                        Some(MEASURE_VALUES)
                    } else {
                        None
                    }
                })
                // A blank cannot stand in for a number. An empty captured reference also carries
                // no blank that could match. For nonnumeric reference cells, keep the old match.
                .filter(|key| {
                    rows.iter()
                        .all(|row| row.get(*key).is_some_and(Value::is_number))
                });
            let drawn = drawn_points(chart, j, total, &across_any, &fields, |row| {
                compared_measure.is_some_and(|key| row.get(key).is_some_and(Value::is_null))
                    && cell_confirmed(row)
            });
            let (outcome, not_evaluable, expected, missing, extra) = match &fixture {
                Err(why) => (
                    GateOutcome::NotEvaluable,
                    Some(why.clone()),
                    0,
                    Vec::new(),
                    Vec::new(),
                ),
                Ok(_) if below.is_some() && drawn.is_empty() => (
                    GateOutcome::NotEvaluable,
                    below.clone(),
                    0,
                    Vec::new(),
                    Vec::new(),
                ),
                Ok(_) => {
                    let expected: Vec<Vec<Value>> = pane_marks
                        .iter()
                        .flat_map(|_| rows.iter().map(|row| point(row, &fields)))
                        .collect();
                    let (missing, extra) = unmatched(&expected, &drawn);
                    let outcome = if missing.is_empty() && extra.is_empty() {
                        GateOutcome::Pass
                    } else {
                        GateOutcome::Fail
                    };
                    (outcome, None, expected.len(), missing, extra)
                }
            };
            out.push(G4aTotalData {
                kind: total.kind,
                layer: card,
                outcome,
                not_evaluable,
                fields: fields.iter().map(|f| (*f).to_owned()).collect(),
                expected: u64::try_from(expected).unwrap_or_default(),
                rendered: u64::try_from(drawn.len()).unwrap_or_default(),
                missing: missing.into_iter().take(LISTED_POINTS).collect(),
                extra: extra.into_iter().take(LISTED_POINTS).collect(),
            });
        }
    }
    out
}

fn kind_name(total: &SheetTotal) -> &'static str {
    match total.kind {
        rfm_ir::plan::TotalKind::Rows => "row",
        rfm_ir::plan::TotalKind::Columns => "column",
        rfm_ir::plan::TotalKind::Both => "grand",
        rfm_ir::plan::TotalKind::Subtotals => "sub",
    }
}

fn point(row: &Row, fields: &[&str]) -> Vec<Value> {
    fields
        .iter()
        .map(|f| row.get(*f).cloned().unwrap_or(Value::Null))
        .collect()
}

/// The points the visible marks of layer `j`'s total units carry for `total`: those whose row
/// holds [`TOTAL_MEMBER`] in exactly the fields `total` is taken across, of all the fields any of
/// the sheet's totals is taken across.
fn drawn_points(
    chart: &Value,
    j: usize,
    total: &SheetTotal,
    across_any: &[&str],
    fields: &[&str],
    omit: impl Fn(&Row) -> bool,
) -> Vec<Vec<Value>> {
    let prefix = format!("{}{j}_", rfm_layer_prefix());
    let mut out = Vec::new();
    for layer in chart["layers"].as_array().into_iter().flatten() {
        let name = layer["name"].as_str().unwrap_or_default();
        let is_total_marks = name
            .strip_prefix(&prefix)
            .and_then(|rest| rest.strip_suffix("_total_marks"))
            .is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()));
        if !is_total_marks {
            continue;
        }
        for item in layer["items"].as_array().into_iter().flatten() {
            let Some(datum) = item["datum"].as_object() else {
                continue;
            };
            if hidden(item).is_some() {
                continue;
            }
            let ours = across_any.iter().all(|key| {
                let held = datum.get(*key).and_then(Value::as_str) == Some(TOTAL_MEMBER);
                held == total.across.iter().any(|a| a == key)
            });
            if ours {
                let row: Row = datum.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
                if !omit(&row) {
                    out.push(point(&row, fields));
                }
            }
        }
    }
    out
}

/// The expected points no drawn point matches, and the drawn points matching no expected one, each
/// matched once.
fn unmatched(expected: &[Vec<Value>], drawn: &[Vec<Value>]) -> (Vec<Vec<Value>>, Vec<Vec<Value>>) {
    let mut taken = vec![false; expected.len()];
    let mut extra = Vec::new();
    for point in drawn {
        let found = expected
            .iter()
            .enumerate()
            .find(|(i, e)| !taken[*i] && e.iter().zip(point).all(|(e, d)| agrees(e, d)));
        match found {
            Some((i, _)) => taken[i] = true,
            None => extra.push(point.clone()),
        }
    }
    let missing = expected
        .iter()
        .zip(&taken)
        .filter(|(_, t)| !**t)
        .map(|(e, _)| e.clone())
        .collect();
    (missing, extra)
}

/// Whether a drawn value agrees with the value Tableau shows: a number within half a unit of the
/// shown number's last nonzero digit, anything else exactly.
fn agrees(shown: &Value, drawn: &Value) -> bool {
    match (shown.as_f64(), drawn.as_f64()) {
        (Some(s), Some(d)) if shown.is_number() && drawn.is_number() => {
            (d - s).abs() <= half_unit(s) * (1.0 + 1e-9)
        }
        _ => canonical(shown) == canonical(drawn),
    }
}

/// Half a unit of the last nonzero digit of `shown` written in shortest form; half a unit for 0.
fn half_unit(shown: f64) -> f64 {
    if shown == 0.0 {
        return 0.5;
    }
    let written = format!("{:e}", shown.abs());
    let (mantissa, exponent) = written.split_once('e').unwrap_or((&written, "0"));
    let decimals = mantissa.split_once('.').map_or(0, |(_, d)| d.len());
    let exponent: i32 = exponent.parse().unwrap_or(0);
    let place = exponent - i32::try_from(decimals).unwrap_or(0);
    0.5 * 10f64.powi(place)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_drawn_number_agrees_with_the_number_shown_at_its_precision() {
        assert!(agrees(&json!(178_592), &json!(178_592.3)));
        assert!(!agrees(&json!(178_592), &json!(178_593)));
        assert!(agrees(&json!(178_600), &json!(178_592.3)));
        assert!(agrees(&json!(0.15), &json!(0.1504)));
        assert!(!agrees(&json!(0.15), &json!(0.156)));
        assert!(agrees(&json!("West"), &json!("West")));
        assert!(!agrees(&json!("West"), &json!(1)));
    }
}
