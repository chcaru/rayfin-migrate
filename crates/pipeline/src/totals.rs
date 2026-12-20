//! The totals gate: a total's rows against the tooltips of the total cells Tableau drew.
//!
//! Tableau's summary data lists the marks alone, so a total's only reference is what the
//! rendered view shows for it: the tooltip of a total cell (`oracle evidence --total-cells`). A
//! total cell's tooltip reads `All` for each dimension the total aggregates across, the members
//! of the dimensions it keeps, and the measure's value as displayed. The gate finds, for each
//! such tooltip, the total's row with the members it shows and compares each measure's value
//! at the precision the tooltip displays it with. See `docs/spikes/view-shape.md`, "The totals
//! gate".

use std::collections::BTreeSet;

use rfm_fabric::dax::DaxValue;
use rfm_ir::gates::{Cell, GateOutcome};
use rfm_ir::oracle::{NativeValue, OracleCapture, SummaryData, TooltipSample};
use rfm_ir::plan::{QueryPlan, ResultColumn, ResultSource, ScalarType, TotalPlan};
use serde::Serialize;

use crate::candidate::candidate_from;

/// The most mismatches a report lists.
const MAX_MISMATCHES: usize = 20;

/// What the totals gate found for one total in one scenario.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct TotalGate {
    /// Pass when at least one value was compared and every compared value matches; fail when
    /// one does not; not evaluable when none could be compared.
    pub outcome: GateOutcome,
    /// The total-cell tooltips of this total (those that read `All` for exactly the
    /// dimensions it aggregates across).
    pub tooltips: usize,
    /// The values compared.
    pub compared: usize,
    /// The values that match.
    pub matched: usize,
    /// The values that do not, at most [`MAX_MISMATCHES`].
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub mismatches: Vec<TotalMismatch>,
    /// Lines of the total's tooltips that could not be compared, and why.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub unread: Vec<String>,
    /// Why nothing was compared, when nothing was.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// A total value that does not match what Tableau shows.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct TotalMismatch {
    /// The tooltip, its lines joined by ` / `.
    pub tooltip: String,
    /// The measure's label.
    pub label: String,
    /// The value Tableau shows.
    pub shown: String,
    /// The total's value, or why there is none.
    pub candidate: String,
}

impl TotalGate {
    fn not_evaluable(reason: impl Into<String>) -> Self {
        Self {
            outcome: GateOutcome::NotEvaluable,
            tooltips: 0,
            compared: 0,
            matched: 0,
            mismatches: Vec::new(),
            unread: Vec::new(),
            reason: Some(reason.into()),
        }
    }
}

/// One `label: value` line of a tooltip.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Line {
    label: String,
    value: String,
}

/// The `label: value` lines of a tooltip; other lines (free text) are left out.
fn lines(sample: &TooltipSample) -> Vec<Line> {
    sample
        .lines
        .iter()
        .filter_map(|line| {
            let text = line.plain();
            let (label, value) = match text.split_once('\t') {
                Some((label, value)) => (label.trim().trim_end_matches(':'), value),
                None => text.split_once(": ")?,
            };
            Some(Line {
                label: label.trim().to_owned(),
                value: value.trim().to_owned(),
            })
        })
        .collect()
}

/// A value as a tooltip displays it: the number in display units, the decimals shown, and the
/// factor from the value to the display units (100 for a percentage, 1/1000 for thousands).
#[derive(Debug, Clone, Copy, PartialEq)]
struct Shown {
    number: f64,
    decimals: i32,
    scale: f64,
}

/// Reads a number as Tableau displays it in English: thousands separators, a currency or
/// other prefix, a `%` or `K`/`M`/`B` (display units) suffix, a leading minus or parentheses
/// for a negative number. `None` when the text is not such a number.
fn shown(text: &str) -> Option<Shown> {
    let mut text = text.trim();
    let mut negative = false;
    if let Some(inner) = text.strip_prefix('(').and_then(|t| t.strip_suffix(')')) {
        negative = true;
        text = inner.trim();
    }
    let mut scale = 1.0;
    for (suffix, factor) in [("%", 100.0), ("K", 1e-3), ("M", 1e-6), ("B", 1e-9)] {
        if let Some(rest) = text.strip_suffix(suffix) {
            scale = factor;
            text = rest.trim_end();
            break;
        }
    }
    let start =
        text.find(|c: char| c.is_ascii_digit() || c == '-' || c == '\u{2212}' || c == '.')?;
    let (prefix, mut digits) = text.split_at(start);
    // A currency sign or code may come first (`$`, `US$`, `€`); a word may not.
    if prefix.chars().any(|c| c.is_lowercase()) {
        return None;
    }
    if let Some(rest) = digits.strip_prefix(['-', '\u{2212}']) {
        negative = !negative;
        digits = rest;
    }
    let digits = digits.trim_end_matches(|c: char| !c.is_ascii_digit());
    if digits.is_empty()
        || !digits
            .chars()
            .all(|c| c.is_ascii_digit() || c == ',' || c == '.')
    {
        return None;
    }
    let plain: String = digits.chars().filter(|c| *c != ',').collect();
    let decimals = plain.split_once('.').map_or(0, |(_, fraction)| {
        i32::try_from(fraction.len()).unwrap_or(i32::MAX)
    });
    let number: f64 = plain.parse().ok()?;
    Some(Shown {
        number: if negative { -number } else { number },
        decimals,
        scale,
    })
}

/// Whether `value` displays as `shown`: within half a unit of the last digit shown.
fn displays_as(value: f64, shown: Shown) -> bool {
    let scaled = value * shown.scale;
    let half = 0.5 * 10f64.powi(-shown.decimals);
    (scaled - shown.number).abs() <= half * (1.0 + 1e-9) + 1e-12 * shown.number.abs()
}

/// The labels a tooltip gives a measure column of the summary data (`SUM(Sales)` is `Sales`,
/// `AVG(Sales)` is `Avg. Sales`); the field name itself is always one.
fn measure_labels(field_name: &str) -> Vec<String> {
    let mut labels = vec![field_name.to_owned()];
    if let Some((function, rest)) = field_name.split_once('(')
        && let Some(inner) = rest.strip_suffix(')')
    {
        match function {
            "SUM" | "AGG" | "ATTR" | "USER" => labels.push(inner.to_owned()),
            "AVG" => labels.push(format!("Avg. {inner}")),
            "MIN" => labels.push(format!("Min. {inner}")),
            "MAX" => labels.push(format!("Max. {inner}")),
            "MEDIAN" => labels.push(format!("Median {inner}")),
            _ => {}
        }
    }
    labels
}

fn summary<'a>(
    capture: &'a OracleCapture,
    scenario: &str,
    worksheet: &str,
) -> Option<&'a SummaryData> {
    capture
        .scenario(scenario)?
        .sheets
        .iter()
        .flat_map(|sheet| &sheet.worksheets)
        .find(|w| w.name == worksheet)?
        .data
        .captured()
}

fn column_index(data: &SummaryData, field: &str) -> Option<usize> {
    data.columns
        .iter()
        .position(|c| c.field_id.as_deref() == Some(field))
}

/// Whether a candidate cell is the native value Tableau reports.
fn same(cell: &Cell, native: &NativeValue) -> bool {
    match (cell, native) {
        (Cell::Null, NativeValue::Null) => true,
        (Cell::Boolean(a), NativeValue::Boolean(b)) => a == b,
        (Cell::Text(a), NativeValue::String(b)) => a == b,
        (Cell::Integer(a), NativeValue::Number(b)) => {
            b.as_f64().is_some_and(|b| close(*a as f64, b))
        }
        (Cell::Real(a), NativeValue::Number(b)) => b.as_f64().is_some_and(|b| close(*a, b)),
        (Cell::Date { date: a }, NativeValue::Date { date: b }) => a == b,
        (Cell::Date { date: a }, NativeValue::DateTime { date_time: b }) => {
            b.strip_prefix(a.as_str()).is_some_and(|t| {
                t.trim_start_matches(['T', ' '])
                    .trim_start_matches(['0', ':', '.'])
                    .is_empty()
            })
        }
        (Cell::DateTime { date_time: a }, NativeValue::DateTime { date_time: b }) => {
            a.trim_end_matches(['0', '.']) == b.trim_end_matches(['0', '.'])
        }
        _ => false,
    }
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1e-9 * a.abs().max(b.abs()).max(1.0)
}

fn number(cell: &Cell) -> Option<f64> {
    match cell {
        #[allow(clippy::cast_precision_loss)]
        Cell::Integer(i) => Some(*i as f64),
        Cell::Real(r) => Some(*r),
        _ => None,
    }
}

/// What a result column is to the gate.
enum Role {
    /// A dimension the total keeps: the tooltip shows its member.
    Key,
    /// Measure Names: which measure a row of a Measure Values result holds.
    Names,
    /// A value the tooltip shows under the measure's label.
    Value,
    /// Not compared (the grain of a row, a parameter shown on the view).
    Other,
}

fn role(column: &ResultColumn) -> Role {
    match &column.source {
        ResultSource::GroupBy { .. } => Role::Key,
        ResultSource::MeasureNames => Role::Names,
        ResultSource::Measure { .. }
        | ResultSource::TableCalc { .. }
        | ResultSource::MeasureValues { .. } => Role::Value,
        _ => Role::Other,
    }
}

/// Judges one total against the total-cell tooltips of its worksheet in one scenario.
///
/// `sheet` is the worksheet's query (for the labels of the dimensions the total aggregates
/// across), `query` the total's, `names` and `rows` its result, and `tooltips` every total-cell
/// tooltip read on the worksheet's zones in the scenario.
#[must_use]
#[allow(clippy::too_many_arguments)]
pub fn judge(
    capture: &OracleCapture,
    scenario: &str,
    worksheet: &str,
    sheet: &QueryPlan,
    total: &TotalPlan,
    query: &QueryPlan,
    names: &[&str],
    rows: &[Vec<DaxValue>],
    tooltips: &[&TooltipSample],
) -> TotalGate {
    let Some(data) = summary(capture, scenario, worksheet) else {
        return TotalGate::not_evaluable("the capture has no summary data for the worksheet");
    };
    let label_of = |column: &ResultColumn| {
        column_index(data, &column.oracle_field)
            .map(|i| data.columns[i].field_name.trim().to_owned())
    };
    let mut across = BTreeSet::new();
    for instance in &total.across {
        let Some(label) = sheet
            .result
            .iter()
            .find(|c| &c.instance == instance)
            .and_then(&label_of)
        else {
            return TotalGate::not_evaluable(
                "a dimension the total aggregates across has no column in the summary data",
            );
        };
        across.insert(label);
    }
    let candidate = match candidate_from(query, names, rows) {
        Ok(candidate) => candidate.table,
        Err(error) => return TotalGate::not_evaluable(format!("the total's result: {error}")),
    };
    // Measure Names' members by label: the member's field id is the value of Measure Names.
    let names_column = data.columns.iter().position(|c| {
        c.field_id
            .as_deref()
            .is_some_and(|f| f.ends_with("[:Measure Names]"))
    });
    let mut gate = TotalGate {
        outcome: GateOutcome::NotEvaluable,
        tooltips: 0,
        compared: 0,
        matched: 0,
        mismatches: Vec::new(),
        unread: Vec::new(),
        reason: None,
    };
    let mut unread = BTreeSet::new();
    let mut failed = 0usize;
    for sample in tooltips {
        let lines = lines(sample);
        let all: BTreeSet<String> = lines
            .iter()
            .filter(|l| l.value == "All")
            .map(|l| l.label.clone())
            .collect();
        if all.is_empty() || all != across {
            continue;
        }
        gate.tooltips += 1;
        let text = lines
            .iter()
            .map(|l| format!("{}: {}", l.label, l.value))
            .collect::<Vec<_>>()
            .join(" / ");
        // The rows the tooltip's members select, and the lines they read.
        let mut selected: Vec<usize> = (0..candidate.rows.len()).collect();
        let mut used: BTreeSet<usize> = lines
            .iter()
            .enumerate()
            .filter(|(_, l)| l.value == "All")
            .map(|(i, _)| i)
            .collect();
        let mut keyed = true;
        for (c, column) in query.result.iter().enumerate() {
            if !matches!(role(column), Role::Key) {
                continue;
            }
            let Some(index) = column_index(data, &column.oracle_field) else {
                unread.insert(
                    "a dimension the total keeps has no column in the summary data".to_owned(),
                );
                keyed = false;
                break;
            };
            let label = data.columns[index].field_name.trim();
            let Some((at, line)) = lines.iter().enumerate().find(|(_, l)| l.label == label) else {
                unread.insert(format!("the tooltip does not show `{label}`"));
                keyed = false;
                break;
            };
            used.insert(at);
            let natives: Vec<&NativeValue> = data
                .rows
                .iter()
                .filter_map(|row| row.get(index))
                .filter(|v| v.formatted == line.value)
                .map(|v| &v.value)
                .collect();
            selected.retain(|&r| natives.iter().any(|n| same(&candidate.rows[r][c], n)));
        }
        if !keyed {
            continue;
        }
        for (at, line) in lines.iter().enumerate() {
            if used.contains(&at) {
                continue;
            }
            // The column the label names, and with Measure Values the member it is.
            let mut target = None;
            for (c, column) in query.result.iter().enumerate() {
                match (&column.source, names_column) {
                    (ResultSource::MeasureValues { .. }, Some(n)) => {
                        let member = data.rows.iter().find_map(|row| {
                            let v = row.get(n)?;
                            match &v.value {
                                NativeValue::String(id) if v.formatted == line.label => {
                                    Some(id.clone())
                                }
                                _ => None,
                            }
                        });
                        if let Some(member) = member {
                            target = Some((c, Some(member)));
                        }
                    }
                    (ResultSource::Measure { .. } | ResultSource::TableCalc { .. }, _)
                        if label_of(column)
                            .is_some_and(|f| measure_labels(&f).contains(&line.label)) =>
                    {
                        target = Some((c, None));
                    }
                    _ => {}
                }
                if target.is_some() {
                    break;
                }
            }
            let Some((c, member)) = target else {
                unread.insert(format!("no total column is labelled `{}`", line.label));
                continue;
            };
            let rows: Vec<usize> = match &member {
                Some(member) => {
                    let Some(n) = query
                        .result
                        .iter()
                        .position(|r| r.source == ResultSource::MeasureNames)
                    else {
                        unread.insert(
                            "a Measure Values total has no Measure Names column".to_owned(),
                        );
                        continue;
                    };
                    selected
                        .iter()
                        .copied()
                        .filter(|&r| matches!(&candidate.rows[r][n], Cell::Text(t) if t == member))
                        .collect()
                }
                None => selected.clone(),
            };
            let shown_value = shown(&line.value);
            let blank = line.value.is_empty() || line.value == "Null";
            if shown_value.is_none() && !blank {
                unread.insert(format!("`{}` is not a number the gate reads", line.label));
                continue;
            }
            gate.compared += 1;
            let value = match rows.as_slice() {
                [r] => Ok(number(&candidate.rows[*r][c])),
                [] => Err("no total row has the tooltip's members".to_owned()),
                _ => Err(format!(
                    "{} total rows have the tooltip's members",
                    rows.len()
                )),
            };
            let matches = match (&value, shown_value) {
                (Ok(Some(v)), Some(s)) => displays_as(*v, s),
                (Ok(None), None) => blank,
                _ => false,
            };
            if matches {
                gate.matched += 1;
            } else {
                failed += 1;
                if gate.mismatches.len() < MAX_MISMATCHES {
                    gate.mismatches.push(TotalMismatch {
                        tooltip: text.clone(),
                        label: line.label.clone(),
                        shown: line.value.clone(),
                        candidate: match value {
                            Ok(Some(v)) => format!("{v}"),
                            Ok(None) => "null".to_owned(),
                            Err(why) => why,
                        },
                    });
                }
            }
        }
    }
    gate.unread = unread.into_iter().collect();
    gate.outcome = if failed > 0 {
        GateOutcome::Fail
    } else if gate.compared > 0 {
        GateOutcome::Pass
    } else {
        gate.reason = Some(if gate.tooltips == 0 {
            "no total-cell tooltip of this total was read".to_owned()
        } else {
            "no value of the total's tooltips could be compared".to_owned()
        });
        GateOutcome::NotEvaluable
    };
    gate
}

/// The deliberate violation [`rfm_plan::Deviation::TotalSumsMarks`]: the total's rows as the
/// sum of the worksheet's own rows (`names`, `rows`) across the total's dimensions, in the
/// columns of the total's query. Each kept column groups; each value column is summed, null
/// when every summed value is.
///
/// # Errors
///
/// When a column of the total is not in the worksheet's result.
pub fn sum_of_marks(
    query: &QueryPlan,
    names: &[&str],
    rows: &[Vec<DaxValue>],
) -> Result<(Vec<String>, Vec<Vec<DaxValue>>), String> {
    let columns: Vec<(usize, bool)> = query
        .result
        .iter()
        .map(|column| {
            let name = crate::candidate::result_name(column);
            let index = names
                .iter()
                .position(|n| *n == name)
                .ok_or_else(|| format!("the worksheet's result has no column `{name}`"))?;
            Ok((index, matches!(role(column), Role::Value)))
        })
        .collect::<Result<_, String>>()?;
    let mut groups: Vec<(Vec<DaxValue>, Vec<Option<f64>>)> = Vec::new();
    for row in rows {
        let key: Vec<DaxValue> = columns
            .iter()
            .filter(|(_, value)| !value)
            .map(|(i, _)| row.get(*i).cloned().unwrap_or(DaxValue::Blank))
            .collect();
        let values: Vec<Option<f64>> = columns
            .iter()
            .filter(|(_, value)| *value)
            .map(|(i, _)| match row.get(*i) {
                Some(DaxValue::Int64(v)) => Some(*v as f64),
                Some(DaxValue::Double(v)) => Some(*v),
                Some(DaxValue::Decimal(v)) => v.parse().ok(),
                _ => None,
            })
            .collect();
        match groups.iter_mut().find(|(k, _)| *k == key) {
            Some((_, sums)) => {
                for (sum, value) in sums.iter_mut().zip(values) {
                    if let Some(v) = value {
                        *sum = Some(sum.unwrap_or(0.0) + v);
                    }
                }
            }
            None => groups.push((key, values)),
        }
    }
    let out_names = query
        .result
        .iter()
        .map(crate::candidate::result_name)
        .collect();
    let out_rows = groups
        .into_iter()
        .map(|(key, sums)| {
            let (mut key, mut sums) = (key.into_iter(), sums.into_iter());
            query
                .result
                .iter()
                .zip(&columns)
                .map(|(column, (_, value))| {
                    if !*value {
                        return key.next().unwrap_or(DaxValue::Blank);
                    }
                    match sums.next().flatten() {
                        None => DaxValue::Blank,
                        #[allow(clippy::cast_possible_truncation)]
                        Some(sum) if column.value_type == ScalarType::Integer => {
                            DaxValue::Int64(sum.round() as i64)
                        }
                        Some(sum) => DaxValue::Double(sum),
                    }
                })
                .collect()
        })
        .collect();
    Ok((out_names, out_rows))
}

#[cfg(test)]
mod tests;
