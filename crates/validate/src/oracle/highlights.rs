//! The marks Tableau highlights, read from its own model at a scenario's end.
//!
//! The Embedding API cannot tell which marks a highlight action highlights. Tableau's model in
//! the view's frame can: each dashboard zone lists its highlighted marks as tuple ids, and the
//! zone's pane data maps each tuple id to indices into the data dictionary.
//! `assets/highlights.js` extracts those per zone; this module decides what decodes, and fails
//! closed: a worksheet whose highlighted tuples do not all decode into native values records a
//! failure, never a partial table.
//!
//! Some cells hold only the text Tableau displays (a true/false calculation, a date part shown as
//! text): the dictionary has no value for them. Such a text decodes through the summary data of
//! the same worksheet read in the same state, and only when it stands there for exactly one
//! native value of the same field; never from the column's type or the locale.
//!
//! A highlighted id that no pane draws is kept apart, in `null_axis`, only when it is a mark with
//! a null on a continuous axis of its pane: it sits right before the first tuple of a pane's group,
//! and the summary data has rows of that group with a null on that axis field. Any other undrawn
//! id fails the worksheet.

use std::collections::{BTreeMap, BTreeSet};

use rfm_ir::oracle::{
    Column, Failure, FailureReason, HighlightCapture, HighlightPane, HighlightTable, NativeValue,
    NonFinite, NullAxisMarks, SummaryData,
};
use serde::Deserialize;
use serde_json::Value;

/// The reader, a function expression evaluated in the view's frame.
pub(super) const HIGHLIGHTS_JS: &str = include_str!("assets/highlights.js");

/// What the reader returned.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WireHighlights {
    /// Why the model could not be read at all.
    #[serde(default)]
    missing: Option<String>,
    /// Per requested zone id; `null` for a zone without a selection model.
    #[serde(default)]
    zones: BTreeMap<String, Option<WireZone>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WireZone {
    /// Whether the zone is drawn as image tiles from Tableau's server.
    #[serde(default)]
    server_rendered: bool,
    tuples: Vec<i64>,
    #[serde(default)]
    others: Vec<String>,
    #[serde(default)]
    columns: Vec<WireColumn>,
    #[serde(default)]
    panes: Vec<WirePane>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WireColumn {
    #[serde(rename = "fn")]
    field_id: String,
    #[serde(default)]
    caption: Option<String>,
    data_type: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WirePane {
    /// Indices into the zone's columns: the dimensions this pane carries.
    columns: Vec<usize>,
    rows: Vec<WireRow>,
    /// Every tuple id the pane draws, in the pane's order.
    #[serde(default)]
    ids: Vec<i64>,
    /// The fields on the pane's axes (column-instance names).
    #[serde(default)]
    axes: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WireRow {
    tuple_id: i64,
    cells: Vec<Value>,
}

/// Decodes the reader's result for the dashboard's worksheets, given as `(zone id, worksheet)`
/// (the Embedding API's dashboard object ids). `read` is the reader's result, or why it could
/// not run; every worksheet then records that failure. `summary` gives a worksheet's summary
/// data read in the same state, when there is one, for the cells that hold only displayed text.
/// Sorted by worksheet; a worksheet with nothing highlighted is left out.
pub(super) fn decode<'a>(
    worksheets: &[(i64, String)],
    read: Result<Value, Failure>,
    summary: impl Fn(&str) -> Option<&'a SummaryData>,
) -> Vec<HighlightCapture> {
    let mut zones: BTreeMap<&str, i64> = BTreeMap::new();
    for (zone, worksheet) in worksheets {
        zones.entry(worksheet.as_str()).or_insert(*zone);
    }
    let wire = read.and_then(|value| {
        let wire: WireHighlights = serde_json::from_value(value).map_err(|error| {
            Failure::new(
                FailureReason::InvalidResult,
                format!("the highlight reader returned an unexpected shape: {error}"),
            )
        })?;
        match wire.missing {
            Some(missing) => Err(Failure::new(FailureReason::InvalidResult, missing)),
            None => Ok(wire),
        }
    });
    let mut out = Vec::new();
    for (worksheet, zone) in zones {
        let decoded = match &wire {
            Err(failure) => Err((
                Failure {
                    message: format!("reading the highlights: {}", failure.message),
                    ..failure.clone()
                },
                0,
                0,
            )),
            Ok(wire) => match wire.zones.get(&zone.to_string()) {
                Some(Some(zone)) => decode_zone(zone, summary(worksheet)),
                _ => Err((
                    invalid(format!("Tableau's model has no selection for zone {zone}")),
                    0,
                    0,
                )),
            },
        };
        match decoded {
            Ok(None) => {}
            Ok(Some(zone)) => out.push(HighlightCapture {
                worksheet: worksheet.to_owned(),
                active: true,
                panes: zone.panes,
                tuple_ids_seen: zone.seen,
                tuple_ids_decoded: zone.decoded,
                null_axis: zone.null_axis,
                failure: None,
            }),
            Err((failure, seen, decoded)) => out.push(failed(worksheet, seen, decoded, failure)),
        }
    }
    out
}

fn failed(worksheet: &str, seen: u32, decoded: u32, failure: Failure) -> HighlightCapture {
    HighlightCapture {
        worksheet: worksheet.to_owned(),
        active: seen > 0,
        panes: Vec::new(),
        tuple_ids_seen: seen,
        tuple_ids_decoded: decoded,
        null_axis: Vec::new(),
        failure: Some(failure),
    }
}

fn invalid(message: impl Into<String>) -> Failure {
    Failure::new(FailureReason::InvalidResult, message)
}

/// A decoded zone: its panes, how many tuple ids it highlights, how many of them decoded, and
/// the others, which no pane draws for a null on an axis.
struct Decoded {
    panes: Vec<HighlightPane>,
    seen: u32,
    decoded: u32,
    null_axis: Vec<NullAxisMarks>,
}

/// A zone that did not decode in full: why, with the tuple ids seen and decoded.
type Undecoded = (Failure, u32, u32);

/// Decodes one zone: `None` when nothing is highlighted. A zone drawn on Tableau's server is not
/// read: Tableau draws its highlighting into the images, and its model can list nothing while
/// marks are highlighted, so an empty list there does not mean that nothing is.
fn decode_zone(
    zone: &WireZone,
    summary: Option<&SummaryData>,
) -> Result<Option<Decoded>, Undecoded> {
    let wanted: BTreeSet<i64> = zone.tuples.iter().copied().collect();
    let seen = count(wanted.len());
    if zone.server_rendered {
        let failure = Failure::new(
            FailureReason::ServerRendered,
            "Tableau drew the zone on its server as images: its model does not tell which marks \
             are highlighted",
        );
        return Err((failure, seen, 0));
    }
    if wanted.is_empty() {
        if zone.others.is_empty() {
            return Ok(None);
        }
        let why = format!("Tableau highlights {} but no marks", zone.others.join(", "));
        return Err((invalid(why), 0, 0));
    }
    let columns: Vec<Result<Column, String>> = zone.columns.iter().map(column).collect();
    let mut decoded = BTreeSet::new();
    let mut first_problem: Option<String> = None;
    let mut panes = Vec::new();
    // Per pane: its columns and its decoded highlighted rows by tuple id.
    let mut by_pane: Vec<PaneRows> = Vec::new();
    for (index, pane) in zone.panes.iter().enumerate() {
        let mut table_columns = Vec::with_capacity(pane.columns.len());
        let mut pane_problem = None;
        for &i in &pane.columns {
            match columns.get(i) {
                Some(Ok(column)) => table_columns.push(column.clone()),
                Some(Err(problem)) => {
                    pane_problem.get_or_insert_with(|| problem.clone());
                }
                None => {
                    pane_problem.get_or_insert_with(|| {
                        format!("pane {index} names column {i}, which the zone does not have")
                    });
                }
            }
        }
        let mut rows: Vec<Vec<NativeValue>> = Vec::new();
        let mut by_id = BTreeMap::new();
        for row in pane
            .rows
            .iter()
            .filter(|row| wanted.contains(&row.tuple_id))
        {
            let values = match &pane_problem {
                Some(problem) => Err(problem.clone()),
                None => decode_row(&table_columns, row, summary),
            };
            match values {
                Ok(values) => {
                    decoded.insert(row.tuple_id);
                    by_id.insert(row.tuple_id, values.clone());
                    // Marks with the same values (for example one per measure) are one row.
                    if !rows.contains(&values) {
                        rows.push(values);
                    }
                }
                Err(problem) => {
                    first_problem.get_or_insert(problem);
                }
            }
        }
        if !rows.is_empty() {
            panes.push(HighlightPane {
                pane: count(index),
                table: HighlightTable {
                    columns: table_columns.clone(),
                    rows,
                },
            });
        }
        by_pane.push((table_columns, by_id));
    }
    let drawn = count(decoded.len());
    let mut null_axis = Vec::new();
    if drawn < seen {
        let why = match first_problem {
            Some(problem) => problem,
            None => {
                let undrawn: BTreeSet<i64> = wanted.difference(&decoded).copied().collect();
                match null_axis_marks(zone, &by_pane, &undrawn, summary) {
                    Ok(marks) => {
                        null_axis = marks;
                        String::new()
                    }
                    Err(why) => format!("the others are not in the zone's panes, and {why}"),
                }
            }
        };
        if null_axis.is_empty() {
            let failure = invalid(format!(
                "{drawn} of {seen} highlighted tuples decoded: {why}"
            ));
            return Err((failure, seen, drawn));
        }
    }
    Ok(Some(Decoded {
        panes,
        seen,
        decoded: drawn,
        null_axis,
    }))
}

/// Accounts for the highlighted tuple ids that no pane draws (`undrawn`), or says why they
/// cannot be. Tableau lists a highlighted mark whose row has a null on a continuous axis (a
/// month on a sparkline's axis, say) and draws it in no pane: the mark has no position. An id
/// counts as such only when what Tableau sends shows it, never on the ground that the chart is
/// drawn:
/// - no pane's tuple ids hold it;
/// - it sits, alone or in a run of such ids, right before a pane's tuple that starts a group:
///   the first of the pane or one whose discrete dimensions differ from the tuple before it.
///   Tableau numbers a pane's rows in its order, nulls first, so the run belongs to that group;
/// - that tuple and the one before it are highlighted and decoded, so their groups are known;
/// - the pane has a continuous axis, and the worksheet's view data (its summary data read in the
///   same state, not truncated) has at least as many rows of the group (same discrete
///   dimensions) with a null on a field of that axis as the run has ids.
///
/// An id any of these does not hold for fails the zone closed.
fn null_axis_marks(
    zone: &WireZone,
    by_pane: &[PaneRows],
    undrawn: &BTreeSet<i64>,
    summary: Option<&SummaryData>,
) -> Result<Vec<NullAxisMarks>, String> {
    let anywhere: BTreeSet<i64> = zone
        .panes
        .iter()
        .flat_map(|p| p.ids.iter().copied())
        .collect();
    if let Some(id) = undrawn.iter().find(|id| anywhere.contains(id)) {
        return Err(format!("tuple {id} is in a pane without decoding"));
    }
    let summary = summary.ok_or("there is no view data of the worksheet in the same state")?;
    if summary.is_truncated() {
        return Err("the view data is truncated".into());
    }
    let in_summary = |field: &str| {
        summary
            .columns
            .iter()
            .position(|c| c.field_id.as_deref() == Some(field))
    };
    let mut claimed = BTreeSet::new();
    let mut out = Vec::new();
    for (index, (pane, (columns, rows))) in zone.panes.iter().zip(by_pane).enumerate() {
        let mut marks = NullAxisMarks {
            pane: count(index),
            tuple_ids: Vec::new(),
            fields: Vec::new(),
        };
        for (position, &first) in pane.ids.iter().enumerate() {
            let run: Vec<i64> = (1..)
                .map_while(|back| first.checked_sub(back).filter(|id| undrawn.contains(id)))
                .collect();
            let Some(&last) = run.first() else { continue };
            let at =
                |why: String| format!("tuple {last}, before tuple {first} of pane {index}, {why}");
            let axes: Vec<(&str, usize)> = pane
                .axes
                .iter()
                .filter(|field| instance(field).is_some_and(|(_, code)| code.starts_with('q')))
                .filter_map(|field| Some((field.as_str(), in_summary(field)?)))
                .collect();
            if axes.is_empty() {
                return Err(at(
                    "has no continuous axis field in the view data on its pane".into(),
                ));
            }
            let key: Vec<(usize, usize)> = columns
                .iter()
                .enumerate()
                .filter_map(|(i, column)| {
                    let field = column.field_id.as_deref()?;
                    let (derivation, code) = instance(field)?;
                    let discrete = code.starts_with('n') || code.starts_with('o');
                    (discrete && !AGGREGATIONS.contains(&derivation)).then_some((i, field))
                })
                .map(|(i, field)| {
                    in_summary(field).map(|s| (i, s)).ok_or_else(|| {
                        at(format!("its group's field {field} is not in the view data"))
                    })
                })
                .collect::<Result<_, _>>()?;
            let group = |id: i64| {
                rows.get(&id)
                    .map(|values| key.iter().map(|&(i, _)| &values[i]).collect::<Vec<_>>())
            };
            let group_of_first = group(first)
                .ok_or_else(|| at("starts no known group: that tuple is not highlighted".into()))?;
            if position > 0 {
                let before = pane.ids[position - 1];
                let group_before = group(before).ok_or_else(|| {
                    at(format!(
                        "cannot be placed: tuple {before} before it is not highlighted"
                    ))
                })?;
                if group_before == group_of_first {
                    return Err(at(
                        "sits inside a group, not before one, so its null is not shown".into(),
                    ));
                }
            }
            let mut nulls = 0;
            let mut fields = BTreeSet::new();
            for row in &summary.rows {
                let same = key
                    .iter()
                    .zip(&group_of_first)
                    .all(|(&(_, s), value)| row.get(s).is_some_and(|cell| cell.value == **value));
                if !same {
                    continue;
                }
                let null: Vec<&str> = axes
                    .iter()
                    .filter(|&&(_, s)| {
                        row.get(s)
                            .is_some_and(|cell| cell.value == NativeValue::Null)
                    })
                    .map(|&(field, _)| field)
                    .collect();
                if !null.is_empty() {
                    nulls += 1;
                    fields.extend(null);
                }
            }
            if run.len() > nulls {
                return Err(at(format!(
                    "is one of {} undrawn tuples before that group, whose view data has {nulls} \
                     rows with a null on an axis field",
                    run.len()
                )));
            }
            claimed.extend(run.iter().copied());
            marks.tuple_ids.extend(run);
            for field in fields {
                if !marks.fields.iter().any(|f| f == field) {
                    marks.fields.push(field.to_owned());
                }
            }
        }
        if !marks.tuple_ids.is_empty() {
            marks.tuple_ids.sort_unstable();
            marks.fields.sort();
            out.push(marks);
        }
    }
    match undrawn.difference(&claimed).next() {
        Some(id) => Err(format!("tuple {id} starts no pane's group")),
        None => Ok(out),
    }
}

/// A pane's columns and its decoded rows by tuple id.
type PaneRows = (Vec<Column>, BTreeMap<i64, Vec<NativeValue>>);

/// The derivations of a column instance that aggregate: such a column is not a mark's group.
const AGGREGATIONS: &[&str] = &[
    "agg", "attr", "avg", "cnt", "cntd", "ctd", "max", "med", "min", "pcto", "std", "stp", "sum",
    "usr", "var", "vrp",
];

/// A column instance's derivation and type code: `[ds].[none:Carrier:nk]` gives `none` and `nk`
/// (`q…` continuous, `n…` or `o…` discrete); a trailing level (`:2`) is skipped.
fn instance(field: &str) -> Option<(&str, &str)> {
    let name = field
        .rsplit("].[")
        .next()?
        .trim_start_matches('[')
        .trim_end_matches(']');
    let mut parts: Vec<&str> = name.split(':').collect();
    if parts.last()?.bytes().all(|b| b.is_ascii_digit()) {
        parts.pop();
    }
    if parts.len() < 3 {
        return None;
    }
    Some((parts[0], parts[parts.len() - 1]))
}

fn count(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

/// A dimension column as a capture column, with the data type the Embedding API would name.
fn column(wire: &WireColumn) -> Result<Column, String> {
    let data_type = api_type(&wire.data_type).ok_or_else(|| {
        format!(
            "column {} has a data type the reader does not know: {}",
            wire.field_id, wire.data_type
        )
    })?;
    Ok(Column {
        field_name: wire
            .caption
            .clone()
            .unwrap_or_else(|| wire.field_id.clone()),
        field_id: Some(wire.field_id.clone()),
        data_type: data_type.to_owned(),
    })
}

/// The Embedding API's name for a data type of Tableau's model.
pub(super) fn api_type(model: &str) -> Option<&'static str> {
    Some(match model {
        "cstring" => "string",
        "integer" => "int",
        "real" => "float",
        "boolean" => "bool",
        "date" => "date",
        "datetime" => "date-time",
        _ => return None,
    })
}

fn decode_row(
    columns: &[Column],
    row: &WireRow,
    summary: Option<&SummaryData>,
) -> Result<Vec<NativeValue>, String> {
    if row.cells.len() != columns.len() {
        return Err(format!(
            "tuple {} has {} cells for {} columns",
            row.tuple_id,
            row.cells.len(),
            columns.len()
        ));
    }
    columns
        .iter()
        .zip(&row.cells)
        .map(|(column, cell)| {
            let field = column.field_id.as_deref().unwrap_or(&column.field_name);
            let no_value = |why: &str| {
                format!(
                    "tuple {} has no native value for {field}: {cell}{why}",
                    row.tuple_id
                )
            };
            if let Some(value) = native(&column.data_type, cell) {
                return Ok(value);
            }
            match displayed(&column.data_type, cell) {
                Some(text) => by_display(summary, field, text).map_err(|why| no_value(&why)),
                None => Err(no_value("")),
            }
        })
        .collect()
}

/// The text of a cell that holds only what Tableau displays: a display alias, or an alias index
/// into the dictionary's strings for a column that is not a string.
pub(super) fn displayed<'v>(data_type: &str, cell: &'v Value) -> Option<&'v str> {
    match cell.as_array()?.as_slice() {
        [Value::String(kind), Value::String(text)]
            if kind == "f" || (kind == "a" && data_type != "string") =>
        {
            Some(text)
        }
        _ => None,
    }
}

/// The native value a displayed text stands for in the field's column of the worksheet's summary
/// data, when it stands there for exactly one; otherwise why not.
fn by_display(
    summary: Option<&SummaryData>,
    field: &str,
    text: &str,
) -> Result<NativeValue, String> {
    let summary = summary
        .ok_or(" (display text only, and no summary data of the worksheet in the same state)")?;
    if summary.is_truncated() {
        return Err(" (display text only, and the summary data is truncated)".into());
    }
    let index = summary
        .columns
        .iter()
        .position(|c| c.field_id.as_deref() == Some(field))
        .ok_or(" (display text only, and the field is not in the summary data)")?;
    let mut values: Vec<&NativeValue> = Vec::new();
    for value in summary.rows.iter().filter_map(|row| row.get(index)) {
        if value.formatted == text && !values.contains(&&value.value) {
            values.push(&value.value);
        }
    }
    match values.as_slice() {
        [value] => Ok((*value).clone()),
        [] => Err(" (display text only, absent from the summary data)".into()),
        many => Err(format!(
            " (display text only, standing for {} native values in the summary data)",
            many.len()
        )),
    }
}

/// The native value of one cell (see `assets/highlights.js` for its forms), or `None` when the
/// cell holds none: a display alias only, an index outside the dictionary, or a value that does
/// not fit the column's type.
pub(super) fn native(data_type: &str, cell: &Value) -> Option<NativeValue> {
    let cell = cell.as_array()?;
    let kind = cell.first()?.as_str()?;
    let raw = cell.get(1);
    match (kind, raw) {
        // A string column's alias index into the dictionary's strings is the value itself.
        ("a", Some(raw)) if data_type == "string" => typed(data_type, raw),
        ("v", Some(raw)) => typed(data_type, raw),
        ("n", Some(Value::String(which))) if matches!(data_type, "int" | "float") => {
            let non_finite = match which.as_str() {
                "NaN" => NonFinite::NaN,
                "Infinity" => NonFinite::Infinity,
                "-Infinity" => NonFinite::NegativeInfinity,
                _ => return None,
            };
            Some(NativeValue::NonFinite { non_finite })
        }
        _ => None,
    }
}

fn typed(data_type: &str, raw: &Value) -> Option<NativeValue> {
    // Tableau's dictionary writes a missing value as `%null%`.
    if raw.is_null() || raw.as_str() == Some("%null%") {
        return Some(NativeValue::Null);
    }
    match (data_type, raw) {
        ("string", Value::String(s)) => Some(NativeValue::String(s.clone())),
        ("int" | "float", Value::Number(n)) => Some(NativeValue::Number(n.clone())),
        ("bool", Value::Bool(b)) => Some(NativeValue::Boolean(*b)),
        ("date", Value::String(s)) => {
            let date = s.strip_suffix(" 00:00:00").unwrap_or(s);
            is_date(date).then(|| NativeValue::Date {
                date: date.to_owned(),
            })
        }
        ("date-time", Value::String(s)) => {
            let (date, time) = s.split_once(' ')?;
            (is_date(date) && is_time(time)).then(|| NativeValue::DateTime {
                date_time: format!("{date}T{time}"),
            })
        }
        _ => None,
    }
}

fn is_date(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 10
        && b[4] == b'-'
        && b[7] == b'-'
        && b.iter()
            .enumerate()
            .all(|(i, c)| i == 4 || i == 7 || c.is_ascii_digit())
}

fn is_time(s: &str) -> bool {
    let (clock, fraction) = s.split_once('.').unwrap_or((s, "0"));
    let b = clock.as_bytes();
    b.len() == 8
        && b[2] == b':'
        && b[5] == b':'
        && b.iter()
            .enumerate()
            .all(|(i, c)| i == 2 || i == 5 || c.is_ascii_digit())
        && !fraction.is_empty()
        && fraction.bytes().all(|c| c.is_ascii_digit())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn text(s: &str) -> NativeValue {
        NativeValue::String(s.into())
    }

    fn string_column(name: &str) -> Value {
        json!({ "fn": format!("[ds].[none:{name}:nk]"), "caption": name, "dataType": "cstring" })
    }

    fn read(zones: Value) -> Result<Value, Failure> {
        Ok(json!({ "zones": zones }))
    }

    fn only(worksheets: &[(i64, String)], zones: Value) -> HighlightCapture {
        let mut out = decode(worksheets, read(zones), |_| None);
        assert_eq!(out.len(), 1, "{out:?}");
        out.remove(0)
    }

    fn sheet(zone: i64) -> Vec<(i64, String)> {
        vec![(zone, "W".into())]
    }

    #[test]
    fn panes_with_different_tuples_and_dimensions_keep_their_own_tables() {
        let zone = json!({
            "tuples": [1, 5],
            "columns": [string_column("A"), string_column("B")],
            "panes": [
                { "columns": [0, 1], "rows": [
                    { "tupleId": 1, "cells": [["v", "x"], ["v", "p"]] },
                    { "tupleId": 2, "cells": [["v", "y"], ["v", "p"]] },
                ] },
                { "columns": [0], "rows": [{ "tupleId": 5, "cells": [["a", "z"]] }] },
            ],
        });
        let capture = only(&sheet(7), json!({ "7": zone }));
        assert!(capture.active && capture.failure.is_none());
        assert_eq!((capture.tuple_ids_seen, capture.tuple_ids_decoded), (2, 2));
        let [first, second] = capture.panes.as_slice() else {
            panic!("{:?}", capture.panes)
        };
        assert_eq!(first.pane, 0);
        assert_eq!(first.table.rows, vec![vec![text("x"), text("p")]]);
        let ids: Vec<_> = first
            .table
            .columns
            .iter()
            .map(|c| c.field_id.as_deref())
            .collect();
        assert_eq!(ids, [Some("[ds].[none:A:nk]"), Some("[ds].[none:B:nk]")]);
        assert_eq!(first.table.columns[0].field_name, "A");
        assert_eq!(first.table.columns[0].data_type, "string");
        assert_eq!(second.pane, 1);
        assert_eq!(second.table.columns.len(), 1);
        assert_eq!(second.table.rows, vec![vec![text("z")]]);
    }

    #[test]
    fn a_dual_axis_lists_each_mark_once_per_pane() {
        // Two ids per mark: each axis's pane has its own tuple ids for the same marks.
        let pane = |first: i64| {
            json!({ "columns": [0], "rows": [
                { "tupleId": first, "cells": [["v", "a"]] },
                { "tupleId": first + 1, "cells": [["v", "b"]] },
            ] })
        };
        let zone = json!({
            "tuples": [1, 3, 3],
            "columns": [string_column("A")],
            "panes": [pane(1), pane(3)],
        });
        let capture = only(&sheet(7), json!({ "7": zone }));
        assert_eq!((capture.tuple_ids_seen, capture.tuple_ids_decoded), (2, 2));
        let tables: Vec<_> = capture
            .panes
            .iter()
            .map(|p| (p.pane, p.table.rows.clone()))
            .collect();
        assert_eq!(
            tables,
            [(0, vec![vec![text("a")]]), (1, vec![vec![text("a")]])]
        );
    }

    #[test]
    fn marks_with_the_same_values_are_one_row() {
        let zone = json!({
            "tuples": [1, 2],
            "columns": [string_column("A")],
            "panes": [{ "columns": [0], "rows": [
                { "tupleId": 1, "cells": [["v", "a"]] },
                { "tupleId": 2, "cells": [["v", "a"]] },
            ] }],
        });
        let capture = only(&sheet(7), json!({ "7": zone }));
        assert_eq!((capture.tuple_ids_seen, capture.tuple_ids_decoded), (2, 2));
        assert_eq!(capture.panes[0].table.rows, vec![vec![text("a")]]);
    }

    #[test]
    fn values_decode_by_the_column_type() {
        let columns = json!([
            { "fn": "[ds].[tyr:D:qk]", "caption": "D", "dataType": "datetime" },
            { "fn": "[ds].[none:N:qk]", "caption": "N", "dataType": "real" },
            string_column("S"),
            { "fn": "[ds].[none:T:nk]", "caption": "T", "dataType": "date" },
        ]);
        let zone = json!({
            "tuples": [1],
            "columns": columns,
            "panes": [{ "columns": [0, 1, 2, 3], "rows": [{ "tupleId": 1, "cells": [
                ["v", "2021-01-01 00:00:00"], ["n", "NaN"], ["v", "%null%"], ["v", "2021-02-03"],
            ] }] }],
        });
        let capture = only(&sheet(7), json!({ "7": zone }));
        assert_eq!(
            capture.panes[0].table.rows[0],
            [
                NativeValue::DateTime {
                    date_time: "2021-01-01T00:00:00".into()
                },
                NativeValue::NonFinite {
                    non_finite: NonFinite::NaN
                },
                NativeValue::Null,
                NativeValue::Date {
                    date: "2021-02-03".into()
                },
            ]
        );
        let types: Vec<_> = capture.panes[0]
            .table
            .columns
            .iter()
            .map(|c| c.data_type.as_str())
            .collect();
        assert_eq!(types, ["date-time", "float", "string", "date"]);
    }

    #[test]
    fn a_tuple_that_does_not_decode_fails_the_worksheet_closed() {
        let year = json!({ "fn": "[ds].[yr:D:ok]", "caption": "YEAR(D)", "dataType": "integer" });
        let zone = |cell: Value| {
            json!({
                "tuples": [1, 2],
                "columns": [year],
                "panes": [{ "columns": [0], "rows": [
                    { "tupleId": 1, "cells": [["v", 2023]] },
                    { "tupleId": 2, "cells": [cell] },
                ] }],
            })
        };
        // A display alias only, an alias index into the strings for a number, nothing.
        for cell in [json!(["f", "2024"]), json!(["a", "2024"]), json!(["x"])] {
            let capture = only(&sheet(7), json!({ "7": zone(cell.clone()) }));
            assert!(capture.active, "{cell}");
            assert!(capture.panes.is_empty(), "{cell}");
            assert_eq!((capture.tuple_ids_seen, capture.tuple_ids_decoded), (2, 1));
            let failure = capture.failure.expect("a failure");
            assert_eq!(failure.reason, FailureReason::InvalidResult);
            assert!(
                failure
                    .message
                    .starts_with("1 of 2 highlighted tuples decoded"),
                "{failure}"
            );
        }
        // A tuple id the zone's panes do not hold.
        let zone = json!({ "tuples": [9], "columns": [year], "panes": [] });
        let capture = only(&sheet(7), json!({ "7": zone }));
        assert_eq!((capture.tuple_ids_seen, capture.tuple_ids_decoded), (1, 0));
        assert!(capture.failure.is_some());
        // A column of a type the reader does not know.
        let zone = json!({
            "tuples": [1],
            "columns": [{ "fn": "[ds].[none:G:nk]", "caption": "G", "dataType": "spatial" }],
            "panes": [{ "columns": [0], "rows": [{ "tupleId": 1, "cells": [["v", "p"]] }] }],
        });
        assert!(only(&sheet(7), json!({ "7": zone })).failure.is_some());
    }

    #[test]
    fn nothing_highlighted_leaves_the_worksheet_out_and_other_highlights_fail() {
        let worksheets = vec![(1, "B".into()), (2, "A".into()), (3, "C".into())];
        let zones = json!({
            "1": { "tuples": [] },
            "2": { "tuples": [], "others": ["legend-items"] },
            "3": null,
        });
        let out = decode(&worksheets, read(zones), |_| None);
        let names: Vec<_> = out.iter().map(|h| h.worksheet.as_str()).collect();
        assert_eq!(names, ["A", "C"]);
        assert!(out.iter().all(|h| !h.active && h.failure.is_some()));
    }

    #[test]
    fn a_zone_drawn_on_the_server_is_not_read_even_when_its_list_is_empty() {
        let worksheets = vec![(1, "A".into()), (2, "B".into())];
        let zones = json!({
            "1": { "serverRendered": true, "tuples": [] },
            "2": { "serverRendered": false, "tuples": [] },
        });
        let out = decode(&worksheets, read(zones), |_| None);
        assert_eq!(out.len(), 1, "{out:?}");
        assert_eq!(out[0].worksheet, "A");
        assert!(!out[0].active && out[0].panes.is_empty());
        let failure = out[0].failure.as_ref().expect("a failure");
        assert_eq!(failure.reason, FailureReason::ServerRendered);
    }

    #[test]
    fn a_model_that_cannot_be_read_fails_every_worksheet() {
        let worksheets = vec![(1, "B".into()), (2, "A".into())];
        let missing = decode(&worksheets, Ok(json!({ "missing": "no model" })), |_| None);
        let failed = decode(
            &worksheets,
            Err(Failure::new(FailureReason::Timeout, "no frame")),
            |_| None,
        );
        for out in [missing, failed] {
            let names: Vec<_> = out.iter().map(|h| h.worksheet.as_str()).collect();
            assert_eq!(names, ["A", "B"]);
            assert!(
                out.iter()
                    .all(|h| h.failure.is_some() && h.panes.is_empty())
            );
        }
    }

    /// A zone whose one column holds only displayed text for tuple 1, and the worksheet's summary
    /// data in the same state with `rows` as `(native, formatted)` for that field.
    fn displayed_only(rows: &[(NativeValue, &str)]) -> (Value, SummaryData) {
        let field = "[ds].[none:Flag:nk]";
        let zone = json!({
            "tuples": [1],
            "columns": [{ "fn": field, "caption": "Flag", "dataType": "boolean" }],
            "panes": [{ "columns": [0], "rows": [{ "tupleId": 1, "cells": [["f", "No"]] }] }],
        });
        let summary = SummaryData {
            columns: vec![Column {
                field_name: "Flag".into(),
                field_id: Some(field.into()),
                data_type: "bool".into(),
            }],
            row_count: rows.len() as u64,
            rows: rows
                .iter()
                .map(|(value, formatted)| {
                    vec![rfm_ir::oracle::DataValue::new(value.clone(), *formatted)]
                })
                .collect(),
            row_limit: None,
        };
        (zone, summary)
    }

    fn with_summary(zone: Value, summary: &SummaryData) -> HighlightCapture {
        let mut out = decode(&sheet(7), read(json!({ "7": zone })), |worksheet| {
            (worksheet == "W").then_some(summary)
        });
        assert_eq!(out.len(), 1, "{out:?}");
        out.remove(0)
    }

    #[test]
    fn displayed_text_takes_the_one_native_value_it_stands_for_in_the_summary_data() {
        let (zone, summary) = displayed_only(&[
            (NativeValue::Boolean(false), "No"),
            (NativeValue::Boolean(true), "Yes"),
            (NativeValue::Boolean(false), "No"),
            (NativeValue::Null, "Null"),
        ]);
        let capture = with_summary(zone, &summary);
        assert!(capture.failure.is_none(), "{capture:?}");
        assert_eq!(capture.panes[0].table.rows, [[NativeValue::Boolean(false)]]);
    }

    #[test]
    fn displayed_text_absent_from_the_summary_data_fails_closed() {
        let (zone, summary) = displayed_only(&[(NativeValue::Boolean(true), "Yes")]);
        let capture = with_summary(zone.clone(), &summary);
        let failure = capture.failure.expect("a failure");
        assert!(
            failure.message.contains("absent from the summary data"),
            "{failure}"
        );
        // Without summary data of the same state, or truncated, it fails as well.
        let failure = only(&sheet(7), json!({ "7": zone.clone() }))
            .failure
            .expect("a failure");
        assert!(failure.message.contains("no summary data"), "{failure}");
        let truncated = SummaryData {
            row_count: 5,
            ..summary
        };
        let failure = with_summary(zone, &truncated).failure.expect("a failure");
        assert!(failure.message.contains("truncated"), "{failure}");
    }

    #[test]
    fn displayed_text_standing_for_two_native_values_fails_closed() {
        let (zone, summary) = displayed_only(&[
            (NativeValue::Boolean(false), "No"),
            (NativeValue::Null, "No"),
        ]);
        let capture = with_summary(zone, &summary);
        assert!(capture.panes.is_empty());
        let failure = capture.failure.expect("a failure");
        assert!(
            failure.message.contains("standing for 2 native values"),
            "{failure}"
        );
    }

    const CARRIER: &str = "[ds].[none:Carrier:nk]";
    const MONTH: &str = "[ds].[tmn:Shipped:qk]";

    /// A sparkline beside a text table (synthetic values): pane 0
    /// carries Carrier with no continuous axis; pane 1 Carrier and a continuous month axis, and
    /// draws `sparkline` as `(tuple id, carrier, month)`. Every id in `tuples` is highlighted.
    fn sparkline(tuples: &[i64], sparkline: &[(i64, &str, &str)]) -> Value {
        let row = |(id, carrier, month): &(i64, &str, &str)| json!({ "tupleId": id, "cells": [["v", carrier], ["v", format!("{month} 00:00:00")]] });
        json!({
            "tuples": tuples,
            "columns": [
                { "fn": CARRIER, "caption": "Carrier", "dataType": "cstring" },
                { "fn": MONTH, "caption": "MONTH(Shipped)", "dataType": "datetime" },
            ],
            "panes": [
                { "columns": [0], "ids": [1, 2], "axes": [CARRIER], "rows": [
                    { "tupleId": 1, "cells": [["v", "A"]] },
                    { "tupleId": 2, "cells": [["v", "B"]] },
                ] },
                {
                    "columns": [0, 1],
                    "ids": sparkline.iter().map(|r| r.0).collect::<Vec<_>>(),
                    "axes": [MONTH, CARRIER],
                    "rows": sparkline.iter().map(row).collect::<Vec<_>>(),
                },
            ],
        })
    }

    /// The worksheet's view data: `(carrier, month or None)` rows.
    fn view_data(rows: &[(&str, Option<&str>)]) -> SummaryData {
        let column = |name: &str, id: &str, data_type: &str| Column {
            field_name: name.into(),
            field_id: Some(id.into()),
            data_type: data_type.into(),
        };
        SummaryData {
            columns: vec![
                column("Carrier", CARRIER, "string"),
                column("MONTH(Shipped)", MONTH, "date-time"),
            ],
            row_count: rows.len() as u64,
            rows: rows
                .iter()
                .map(|(carrier, month)| {
                    let month = match month {
                        Some(m) => rfm_ir::oracle::DataValue::new(
                            NativeValue::DateTime {
                                date_time: format!("{m}T00:00:00"),
                            },
                            *m,
                        ),
                        None => rfm_ir::oracle::DataValue::new(NativeValue::Null, "Null"),
                    };
                    vec![
                        rfm_ir::oracle::DataValue::new(text(carrier), *carrier),
                        month,
                    ]
                })
                .collect(),
            row_limit: None,
        }
    }

    #[test]
    fn a_highlighted_mark_with_a_null_on_an_axis_is_kept_apart_from_the_drawn_ones() {
        // Ids 3 and 6 are in no pane: each sits right before its carrier's first drawn month,
        // and the view data has a row of that carrier with no month.
        let zone = sparkline(
            &[1, 2, 3, 4, 5, 6, 7, 8],
            &[
                (4, "A", "2021-07-01"),
                (5, "A", "2021-08-01"),
                (7, "B", "2021-07-01"),
                (8, "B", "2021-08-01"),
            ],
        );
        let summary = view_data(&[
            ("A", None),
            ("A", Some("2021-07-01")),
            ("A", Some("2021-08-01")),
            ("B", None),
            ("B", Some("2021-07-01")),
            ("B", Some("2021-08-01")),
        ]);
        let capture = with_summary(zone, &summary);
        assert!(capture.failure.is_none(), "{capture:?}");
        assert_eq!((capture.tuple_ids_seen, capture.tuple_ids_decoded), (8, 6));
        assert_eq!(
            capture.null_axis,
            [NullAxisMarks {
                pane: 1,
                tuple_ids: vec![3, 6],
                fields: vec![MONTH.into()],
            }]
        );
        assert_eq!(capture.null_axis_count(), 2);
        // The drawn marks alone make the panes.
        assert_eq!(capture.panes.len(), 2);
        assert_eq!(capture.panes[1].table.rows.len(), 4);
    }

    #[test]
    fn a_mark_no_pane_draws_without_a_null_row_of_its_group_fails_closed() {
        let drawn = [
            (4, "A", "2021-07-01"),
            (5, "A", "2021-08-01"),
            (7, "B", "2021-07-01"),
            (8, "B", "2021-08-01"),
        ];
        let tuples = [1, 2, 3, 4, 5, 6, 7, 8];
        // B's view data has no row without a month: id 6 is not shown to be a null.
        let summary = view_data(&[
            ("A", None),
            ("A", Some("2021-07-01")),
            ("A", Some("2021-08-01")),
            ("B", Some("2021-07-01")),
            ("B", Some("2021-08-01")),
        ]);
        let capture = with_summary(sparkline(&tuples, &drawn), &summary);
        assert!(capture.panes.is_empty() && capture.null_axis.is_empty());
        assert_eq!((capture.tuple_ids_seen, capture.tuple_ids_decoded), (8, 6));
        let failure = capture.failure.expect("a failure");
        assert!(
            failure
                .message
                .contains("tuple 6, before tuple 7 of pane 1")
                && failure.message.contains("0 rows with a null"),
            "{failure}"
        );
        // An undrawn id inside a group (between two of A's months) is not placed by a null,
        // even with a null row of A in the view data.
        let inside = [(3, "A", "2021-07-01"), (5, "A", "2021-09-01")];
        let summary = view_data(&[("A", None), ("A", Some("2021-07-01"))]);
        let failure = with_summary(sparkline(&[1, 2, 3, 4, 5], &inside), &summary)
            .failure
            .expect("a failure");
        assert!(failure.message.contains("sits inside a group"), "{failure}");
        // Without the view data of the same state it cannot be shown either.
        let failure = only(&sheet(7), json!({ "7": sparkline(&tuples, &drawn) }))
            .failure
            .expect("a failure");
        assert!(failure.message.contains("no view data"), "{failure}");
    }
}
