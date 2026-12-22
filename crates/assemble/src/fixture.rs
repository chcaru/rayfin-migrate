//! Fixture rows from the oracle capture: what Tableau showed, in the shape the query returns.

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::collections::btree_map::Entry;

use rfm_ir::app::{Fixture, QueryField, QueryFieldRole, QueryFieldType, UnjudgedCells};
use rfm_ir::gates::{Cell, NotEvaluable, NotEvaluableReason};
use rfm_ir::oracle::{
    Column, DataValue, DomainCapture, Evidence, EvidenceCapture, FilterCapture, LabelValue,
    NativeValue, OracleCapture, SummaryData,
};
use rfm_ir::{Diagnostic, NodeId, SupportLevel};
use rfm_validate::gates::g1::layer_null::{self, Status};
use rfm_validate::gates::g1::oracle_summary;
use serde_json::Value;

use crate::codes;
use crate::data::Grain;
use crate::fields::captured_type;

/// The grains of a query whose panes are at different grains, and the field that says a row's.
#[derive(Debug, Clone, Copy)]
pub struct Grains<'g> {
    /// The key of the grain field.
    pub key: &'g str,
    /// The grains, in the order of the grain field's values (1 for the first).
    pub grains: &'g [Grain],
}

/// Tableau's rows of a worksheet as the dashboard opens: the capture's first scenario, read by
/// the rule G1 applies ([`oracle_summary`]), so that the app's fixtures and the gates that
/// compare with them never disagree with G1 about whether the rows are known.
///
/// # Errors
///
/// Why the rows are not known: no capture, a capture without scenarios, or G1's reason.
pub fn rows<'c>(
    capture: Option<&'c OracleCapture>,
    worksheet: &str,
) -> Result<&'c SummaryData, NotEvaluable> {
    let missing = |message: &str| NotEvaluable {
        reason: NotEvaluableReason::ScenarioNotFound,
        message: message.to_owned(),
    };
    let capture = capture.ok_or_else(|| missing("no capture was given"))?;
    let scenario = capture
        .scenarios
        .first()
        .ok_or_else(|| missing("the capture has no scenario"))?;
    oracle_summary(capture, &scenario.id, worksheet).map(|summary| summary.data)
}

/// Tableau's rows of a worksheet in scenario `scenario` of the capture, by the same rule.
///
/// # Errors
///
/// G1's reason.
pub fn rows_in<'c>(
    capture: &'c OracleCapture,
    scenario: &str,
    worksheet: &str,
) -> Result<&'c SummaryData, NotEvaluable> {
    oracle_summary(capture, scenario, worksheet).map(|summary| summary.data)
}

/// The fields gate G1's layer-null rule flags in Tableau's rows of a worksheet in a scenario (the
/// capture's first when `None`), with what the evidence's hovers say of each
/// ([`layer_null::fields`], the one reading of which cells are padding); empty when the rows are
/// not known.
#[must_use]
pub fn padding(
    capture: Option<&OracleCapture>,
    evidence: Option<&EvidenceCapture>,
    scenario: Option<&str>,
    worksheet: &str,
    captured: Result<&SummaryData, &NotEvaluable>,
) -> Vec<layer_null::Field> {
    let (Some(capture), Ok(data)) = (capture, captured) else {
        return Vec::new();
    };
    let Some(scenario) = scenario.or_else(|| capture.scenarios.first().map(|s| s.id.as_str()))
    else {
        return Vec::new();
    };
    layer_null::fields(capture, evidence, scenario, worksheet, data)
}

/// The fields of a query that Tableau's data does not list as columns of their own: the fields a
/// header is sorted by and the values that order a header ([`rfm_ir::plan::OrderValue`]).
#[derive(Debug, Clone, Default)]
pub struct Unlisted<'u> {
    /// The keys of all of them.
    pub keys: &'u [String],
    /// The values that order a header, with what reads each from Tableau's data.
    pub orders: &'u [OrderSource],
}

/// A value that orders a header's members, and where Tableau's data may hold it: a column of the
/// measure the header is sorted by, or the `Measure Values` of the rows whose `Measure Names` is
/// that measure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrderSource {
    /// The key of the order value's field.
    pub key: String,
    /// The key of the sorted header's field.
    pub header: String,
    /// The keys of the headers it is computed within, outermost first.
    pub enclosing: Vec<String>,
    /// How Tableau's data names the measure the header is sorted by (`[datasource].[instance]`).
    pub using: String,
}

/// The fixture of one query, with what could not be taken over as diagnostics. When the query
/// has grains, Tableau's data does not say a row's grain: [`attribute`] infers it.
///
/// `padding` is the layer-null rule's reading of the rows ([`padding`]): where hovers show the
/// listing layer's value, the rows hold it ([`layer_null::listed_rows`]), as the query returns it
/// and as Tableau draws it; where no hover shows the field, its cells are listed in
/// [`Fixture::unjudged`] with G1's cause ([`layer_null::unconfirmed`]); where a hover contradicts
/// it, the cells stay as Tableau lists them.
///
/// `unlisted` are the fields Tableau's data has no column of: their cells are null and listed as
/// missing, without a diagnostic, except an order value the data holds for every row's member
/// ([`order_column`]).
#[must_use]
pub fn fixture(
    query: &str,
    sheet: &NodeId,
    fields: &[QueryField],
    captured: Result<&SummaryData, NotEvaluable>,
    grains: Option<&Grains<'_>>,
    padding: &[layer_null::Field],
    unlisted: &Unlisted<'_>,
) -> (Fixture, Vec<Diagnostic>) {
    let mut diagnostics = Vec::new();
    let mut out = Fixture {
        query: query.to_owned(),
        scenario: None,
        dax: None,
        columns: fields.iter().map(|f| f.column.clone()).collect(),
        rows: Vec::new(),
        missing: None,
        missing_columns: Vec::new(),
        unjudged: None,
    };
    let data = match captured {
        Ok(data) => data,
        Err(missing) => {
            diagnostics.push(
                Diagnostic::warning(
                    codes::NO_FIXTURE,
                    format!(
                        "Tableau's rows for query `{query}` are not known ({}: {}): its fixture is \
                         empty and no gate compares data with it",
                        missing.reason, missing.message
                    ),
                )
                .with_support(SupportLevel::Approximate)
                .with_node(sheet.clone()),
            );
            out.missing = Some(missing);
            return (out, diagnostics);
        }
    };
    let grain_field = grains.and_then(|g| fields.iter().position(|f| f.key == g.key));
    let sources: Vec<Option<usize>> = fields
        .iter()
        .map(|field| source_column(data, field))
        .collect();
    let filled: BTreeMap<usize, Vec<Value>> = unlisted
        .orders
        .iter()
        .filter_map(|order| {
            let f = fields.iter().position(|f| f.key == order.key)?;
            Some((f, order_column(data, fields, &sources, order)?))
        })
        .collect();
    for (i, (field, source)) in fields.iter().zip(&sources).enumerate() {
        match source {
            None if Some(i) == grain_field || filled.contains_key(&i) => {}
            // A column Tableau's data never has: null, and no gate compares it.
            None if unlisted.keys.contains(&field.key) => {
                out.missing_columns.push(field.column.clone());
            }
            None => {
                out.missing_columns.push(field.column.clone());
                diagnostics.push(
                    Diagnostic::warning(
                        codes::FIXTURE_COLUMN,
                        format!(
                            "the capture of query `{query}` has no column `{}`: its fixture values \
                             are null and no gate compares them",
                            field.tableau_id
                        ),
                    )
                    .with_support(SupportLevel::Approximate)
                    .with_node(field.instance.clone()),
                );
            }
            Some(i) => {
                let captured = captured_type(&data.columns[*i].data_type);
                if captured.is_some_and(|t| t != field.value_type) {
                    diagnostics.push(
                        Diagnostic::warning(
                            codes::TYPE_MISMATCH,
                            format!(
                                "field `{}` of query `{query}` is typed {:?} but Tableau returned `{}`",
                                field.key, field.value_type, data.columns[*i].data_type
                            ),
                        )
                        .with_support(SupportLevel::Approximate)
                        .with_node(field.instance.clone()),
                    );
                }
            }
        }
    }
    out.rows = data
        .rows
        .iter()
        .enumerate()
        .map(|(r, row)| {
            fields
                .iter()
                .zip(&sources)
                .enumerate()
                .map(|(f, (field, source))| match filled.get(&f) {
                    Some(column) => column[r].clone(),
                    None => source
                        .and_then(|i| row.get(i))
                        .map_or(Value::Null, |cell| value(&cell.value, field.value_type)),
                })
                .collect()
        })
        .collect();
    // The layer-null rule, on the rows as Tableau lists them, before the rows are attributed to
    // a grain and sorted: confirmed cells take the listing layer's value; by fixture column, the
    // rows of unconfirmed fields are not judged.
    let native_rows: Vec<Vec<Cell>> = data
        .rows
        .iter()
        .map(|row| row.iter().map(|v| Cell::from(&v.value)).collect())
        .collect();
    if let Some(listed) = layer_null::listed_rows(&native_rows, padding) {
        for (r, (before, after)) in native_rows.iter().zip(&listed).enumerate() {
            for (f, field) in fields.iter().enumerate() {
                let Some(c) = sources[f] else { continue };
                if let (Some(old), Some(new), Some(slot)) =
                    (before.get(c), after.get(c), out.rows[r].get_mut(f))
                    && old != new
                {
                    *slot = value(&native(new), field.value_type);
                }
            }
        }
    }
    let not_judged: Vec<&layer_null::Field> = padding
        .iter()
        .filter(|p| p.status() == Status::Unconfirmed)
        .collect();
    let mut unjudged: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for pad in &not_judged {
        for f in (0..fields.len()).filter(|f| sources[*f] == Some(pad.column)) {
            unjudged.entry(f).or_default().extend(&pad.rows);
        }
    }
    if let (Some(grains), Some(column)) = (grains, grain_field) {
        let unattributed = attribute(&mut out, column, grains.grains);
        if unattributed > 0 {
            diagnostics.push(
                Diagnostic::warning(
                    codes::FIXTURE_GRAIN,
                    format!(
                        "{unattributed} of the {} captured rows of query `{query}` cannot be told \
                         apart by grain: their grain is null in the fixture and no gate compares \
                         the sheet's data",
                        out.rows.len()
                    ),
                )
                .with_support(SupportLevel::Approximate)
                .with_node(sheet.clone()),
            );
        }
    }
    let keys: Vec<usize> = grain_field
        .into_iter()
        .chain(
            fields
                .iter()
                .enumerate()
                .filter(|(i, f)| f.role == QueryFieldRole::Dimension && Some(*i) != grain_field)
                .map(|(i, _)| i),
        )
        .collect();
    let mut indexed: Vec<(usize, Vec<Value>)> = std::mem::take(&mut out.rows)
        .into_iter()
        .enumerate()
        .collect();
    indexed.sort_by(|(_, a), (_, b)| {
        keys.iter()
            .map(|&k| query_order(&a[k], &b[k]))
            .find(|o| o.is_ne())
            .unwrap_or(Ordering::Equal)
    });
    let mut position = vec![0; indexed.len()];
    for (new, (old, _)) in indexed.iter().enumerate() {
        position[*old] = new;
    }
    out.rows = indexed.into_iter().map(|(_, row)| row).collect();
    if !unjudged.is_empty() {
        out.unjudged = Some(UnjudgedCells {
            cause: layer_null::unconfirmed(&data.columns, &not_judged).message,
            cells: unjudged
                .into_iter()
                .map(|(f, rows)| {
                    let mut rows: Vec<usize> = rows
                        .iter()
                        .filter_map(|r| position.get(*r).copied())
                        .collect();
                    rows.sort_unstable();
                    rows.dedup();
                    (fields[f].column.clone(), rows)
                })
                .collect(),
        });
    }
    (out, diagnostics)
}

/// The order of two cells as the generated query's `ORDER BY` returns them: the grain, then the
/// grouping columns, ascending, blanks first, text without regard to case. Tableau's summary data
/// lists rows in no display order; sorted so, a fixture is drawn in the order the live query's rows
/// are, which for a field without a sort of its own is the order Tableau draws its members in.
fn query_order(a: &Value, b: &Value) -> Ordering {
    match (a, b) {
        (Value::Null, Value::Null) => Ordering::Equal,
        (Value::Null, _) => Ordering::Less,
        (_, Value::Null) => Ordering::Greater,
        (Value::Number(x), Value::Number(y)) => {
            let (x, y) = (x.as_f64().unwrap_or(0.0), y.as_f64().unwrap_or(0.0));
            x.total_cmp(&y)
        }
        (Value::String(x), Value::String(y)) => x
            .to_lowercase()
            .cmp(&y.to_lowercase())
            .then_with(|| x.cmp(y)),
        (Value::Bool(x), Value::Bool(y)) => x.cmp(y),
        _ => a.to_string().cmp(&b.to_string()),
    }
}

/// Sets the grain of each fixture row (column `column`, 1-based in the order of `grains`), as
/// Tableau's data, which does not carry it, implies it; returns how many rows it leaves null.
///
/// A row whose `Measure Names` holds the value of exactly one grain is that grain's. Otherwise a
/// row is at a grain only if every grouping column and measure of the other grains is null in
/// it. Of the grains a row fits, the one with the fewest nulls among its own columns takes it: a
/// row of a finer grain whose distinguishing values are all null is read as the coarser grain's
/// (stated as a limit; the data cannot tell them apart). Grains with the same columns are copies
/// whose rows Tableau lists once per copy: the k-th of identical rows goes to the k-th copy, and
/// a row that does not occur once per copy is not attributed.
fn attribute(fixture: &mut Fixture, column: usize, grains: &[Grain]) -> usize {
    let position = |name: &String| fixture.columns.iter().position(|c| c == name);
    let own: Vec<Vec<usize>> = grains
        .iter()
        .map(|g| {
            let mut own: Vec<usize> = g
                .group_by
                .iter()
                .chain(&g.measures)
                .filter_map(position)
                .collect();
            own.sort_unstable();
            own
        })
        .collect();
    let all: Vec<usize> = {
        let mut all: Vec<usize> = own.iter().flatten().copied().collect();
        all.sort_unstable();
        all.dedup();
        all
    };
    // Grains with the same columns, by first grain: the copies of each signature, in order.
    let copies: Vec<Vec<usize>> = (0..grains.len())
        .map(|g| (0..grains.len()).filter(|&h| own[h] == own[g]).collect())
        .collect();
    // A row whose `Measure Names` is one grain's value is that grain's, whatever else it holds:
    // Tableau names each layer's rows so.
    let named: Vec<Option<usize>> = fixture
        .rows
        .iter()
        .map(|row| {
            let mut by_name = grains.iter().enumerate().filter_map(|(g, grain)| {
                let (column, value) = grain.named.as_ref()?;
                let cell = position(column).and_then(|i| row.get(i))?;
                (cell.as_str() == Some(value.as_str())).then_some(g)
            });
            let first = by_name.next()?;
            by_name.next().is_none().then_some(first)
        })
        .collect();
    let chosen: Vec<Option<usize>> = fixture
        .rows
        .iter()
        .map(|row| {
            let null = |i: &usize| row.get(*i).is_none_or(Value::is_null);
            let fits = |g: usize| all.iter().filter(|i| !own[g].contains(i)).all(null);
            let nulls = |g: usize| own[g].iter().filter(|i| null(i)).count();
            let candidates: Vec<usize> = (0..grains.len())
                .filter(|&g| copies[g][0] == g && fits(g))
                .collect();
            let best = candidates.iter().map(|&g| nulls(g)).min()?;
            match candidates
                .iter()
                .filter(|&&g| nulls(g) == best)
                .collect::<Vec<_>>()[..]
            {
                [&g] => Some(g),
                _ => None,
            }
        })
        .collect();
    // Copies: the k-th occurrence of a row goes to the k-th copy.
    let mut occurrences: BTreeMap<(usize, String), Vec<usize>> = BTreeMap::new();
    for (r, row) in fixture.rows.iter().enumerate() {
        if let (None, Some(g)) = (named[r], chosen[r]) {
            occurrences
                .entry((g, Value::from(row.clone()).to_string()))
                .or_default()
                .push(r);
        }
    }
    let mut grain_of: Vec<Option<usize>> = named;
    for ((g, _), rows) in &occurrences {
        if rows.len() == copies[*g].len() {
            for (r, copy) in rows.iter().zip(&copies[*g]) {
                grain_of[*r] = Some(*copy);
            }
        }
    }
    let mut unattributed = 0;
    for (r, row) in fixture.rows.iter_mut().enumerate() {
        let grain = grain_of[r];
        if grain.is_none() {
            unattributed += 1;
        }
        row[column] = grain.map_or(Value::Null, |g| Value::from(g + 1));
    }
    unattributed
}

/// The value Tableau's scene gives a totalled dimension of a total cell's mark.
const ALL_MEMBERS: &str = "%all%";

/// The fixture of a grand total's query: the total cells Tableau drew on the worksheet as the
/// dashboard opens, read from the evidence's mark text (the capture's summary data has no total
/// rows). A total cell is a mark whose dimension values read `%all%` for exactly the fields the
/// total is taken across (`across`, by Tableau id); its value is the number its text shows, at the
/// precision shown. With `Measure Names` among the fields, the cell's measure is its
/// `Measure Names` value; without it the query has one measure. The worksheet's first zone whose
/// text was read is used. Where the evidence does not show the total cells, or a cell's text is
/// not one number, the fixture has no rows and says why: the app then draws no total and the
/// gates do not judge it.
#[must_use]
pub fn total_fixture(
    evidence: Option<&EvidenceCapture>,
    query: &str,
    worksheet: &str,
    fields: &[QueryField],
    across: &[&str],
) -> Fixture {
    let mut fixture = Fixture {
        query: query.to_owned(),
        scenario: None,
        dax: None,
        columns: fields.iter().map(|f| f.column.clone()).collect(),
        rows: Vec::new(),
        missing: None,
        missing_columns: Vec::new(),
        unjudged: None,
    };
    match total_cells(evidence, worksheet, fields, across) {
        Ok(rows) => fixture.rows = rows,
        Err(message) => {
            fixture.missing = Some(NotEvaluable {
                reason: NotEvaluableReason::DataNotCaptured,
                message,
            });
        }
    }
    fixture
}

fn total_cells(
    evidence: Option<&EvidenceCapture>,
    worksheet: &str,
    fields: &[QueryField],
    across: &[&str],
) -> Result<Vec<Vec<Value>>, String> {
    let evidence = evidence.ok_or("no evidence capture was given")?;
    let scenario = evidence
        .scenarios
        .first()
        .ok_or("the evidence capture has no scenario")?;
    let labels = scenario
        .sheets
        .iter()
        .flat_map(|sheet| {
            let zones = &sheet.zones;
            sheet
                .labels
                .as_ref()
                .and_then(Evidence::captured)
                .into_iter()
                .flatten()
                .filter(move |z| {
                    zones.iter().any(|zone| {
                        zone.id == z.zone && zone.worksheet.as_deref() == Some(worksheet)
                    })
                })
        })
        .find_map(|z| z.labels.captured())
        .ok_or_else(|| format!("the evidence holds no mark text of `{worksheet}`"))?;
    let across: Vec<usize> = across
        .iter()
        .map(|id| {
            column_index(&labels.columns, id)
                .ok_or_else(|| format!("the mark text of `{worksheet}` has no column `{id}`"))
        })
        .collect::<Result<_, _>>()?;
    let measures: Vec<usize> = (0..fields.len())
        .filter(|&i| fields[i].role == QueryFieldRole::Measure)
        .collect();
    let [measure] = measures[..] else {
        return Err(format!(
            "the total's query has {} measures; a total cell's text gives one",
            measures.len()
        ));
    };
    let sources: Vec<Option<usize>> = fields
        .iter()
        .map(|f| column_index(&labels.columns, &f.tableau_id))
        .collect();
    let all = |v: &LabelValue| matches!(&v.value, Some(NativeValue::String(s)) if s == ALL_MEMBERS);
    let mut rows = Vec::new();
    for mark in &labels.marks {
        let cell = |c: usize| {
            mark.values
                .iter()
                .find(|v| usize::try_from(v.column).is_ok_and(|v| v == c))
        };
        let totalled = |c: usize| cell(c).is_some_and(all);
        if !across.iter().all(|&c| totalled(c))
            || (0..labels.columns.len()).any(|c| !across.contains(&c) && totalled(c))
        {
            continue;
        }
        let text: String = mark
            .lines
            .iter()
            .flat_map(|l| &l.runs)
            .map(|r| r.text.as_str())
            .collect();
        let number = shown_number(&text).ok_or_else(|| {
            format!("a total cell of `{worksheet}` reads `{text}`, which is not one number")
        })?;
        let mut row = Vec::with_capacity(fields.len());
        for (i, field) in fields.iter().enumerate() {
            row.push(if i == measure {
                serde_json::Number::from_f64(number).map_or(Value::Null, Value::Number)
            } else if let Some(c) = sources[i] {
                match cell(c) {
                    Some(v) => match (&v.value, &v.shown) {
                        (Some(native), _) => value(native, field.value_type),
                        (None, Some(shown)) => Value::String(shown.clone()),
                        (None, None) => Value::Null,
                    },
                    None => Value::Null,
                }
            } else {
                return Err(format!(
                    "the mark text of `{worksheet}` has no column `{}`",
                    field.tableau_id
                ));
            });
        }
        rows.push(row);
    }
    if rows.is_empty() {
        return Err(format!(
            "the mark text of `{worksheet}` holds no total cell"
        ));
    }
    Ok(rows)
}

/// The number a cell's text shows, in the field's own units: `1,359,501`, `$1.4M`, `12.5%`,
/// `(3,200)`. A currency sign or code may come first; a word may not.
fn shown_number(text: &str) -> Option<f64> {
    let mut text = text.trim();
    let mut negative = false;
    if let Some(inner) = text.strip_prefix('(').and_then(|t| t.strip_suffix(')')) {
        negative = true;
        text = inner.trim();
    }
    // The suffix's factor, and the decimal places it adds to those shown.
    let mut scale = (1.0, 0);
    for (suffix, factor, places) in [
        ("%", 0.01, 2),
        ("K", 1e3, -3),
        ("M", 1e6, -6),
        ("B", 1e9, -9),
    ] {
        if let Some(rest) = text.strip_suffix(suffix) {
            scale = (factor, places);
            text = rest.trim_end();
            break;
        }
    }
    let start =
        text.find(|c: char| c.is_ascii_digit() || c == '-' || c == '\u{2212}' || c == '.')?;
    let (prefix, mut digits) = text.split_at(start);
    if prefix.chars().any(char::is_lowercase) {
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
    let number: f64 = digits.replace(',', "").parse().ok()?;
    // Scaled so that the shown digits survive: `12.5%` is 0.125, not 0.12500000000000003.
    let decimals = digits.split_once('.').map_or(0, |(_, d)| d.len());
    let places = i32::try_from(decimals).ok()? + scale.1;
    let scaled = number * scale.0;
    let rounded = if places > 0 {
        let p = 10f64.powi(places);
        (scaled * p).round() / p
    } else {
        scaled.round()
    };
    Some(if negative { -rounded } else { rounded })
}

/// The captured column of a query field: by its Tableau id, else by the id without its type
/// suffix (`:nk`, `:ok`, `:qk`) when one column alone has it. A workbook may name an instance
/// with one type and declare another (`[usr:F:ok]` of `type='nominal'`); Tableau's data names it
/// by the declared type (`[usr:F:nk]`).
fn source_column(data: &SummaryData, field: &QueryField) -> Option<usize> {
    column_index(&data.columns, &field.tableau_id)
}

/// [`source_column`] in any list of captured columns.
fn column_index(columns: &[Column], id: &str) -> Option<usize> {
    let exact = columns
        .iter()
        .position(|c| c.field_id.as_deref() == Some(id));
    if exact.is_some() {
        return exact;
    }
    let untyped = |id: &str| {
        ["nk]", "ok]", "qk]"]
            .iter()
            .find_map(|suffix| id.strip_suffix(suffix))
            .map(str::to_owned)
    };
    let wanted = untyped(id)?;
    let mut matching = columns
        .iter()
        .enumerate()
        .filter(|(_, c)| c.field_id.as_deref().and_then(untyped).as_ref() == Some(&wanted))
        .map(|(i, _)| i);
    let first = matching.next()?;
    matching.next().is_none().then_some(first)
}

/// The values of an order field, one per row of Tableau's data, where the data holds the measure
/// the header is sorted by for every row's member: as a column of its own, or as the `Measure
/// Values` of the rows whose `Measure Names` is that measure, which give it for their header
/// member, within its enclosing headers, on every row of that member. `None`, and the column
/// stays null, where a row's member has no value, a member has two, or the query groups by a
/// dimension other than the header, the headers enclosing it and `Measure Names`: its rows are
/// finer than the members and the data holds the measure per row, not per member.
fn order_column(
    data: &SummaryData,
    fields: &[QueryField],
    sources: &[Option<usize>],
    order: &OrderSource,
) -> Option<Vec<Value>> {
    let source = |key: &str| {
        let f = fields.iter().position(|f| f.key == key)?;
        Some((f, sources[f]?))
    };
    let (header, header_column) = source(&order.header)?;
    let enclosing: Vec<(usize, usize)> = order
        .enclosing
        .iter()
        .map(|key| source(key))
        .collect::<Option<_>>()?;
    let member_fields: Vec<usize> = std::iter::once(header)
        .chain(enclosing.iter().map(|(f, _)| *f))
        .collect();
    let finer = fields.iter().enumerate().any(|(f, field)| {
        field.role == QueryFieldRole::Dimension
            && !member_fields.contains(&f)
            && !field.tableau_id.ends_with(MEASURE_NAMES)
    });
    if finer {
        return None;
    }
    let by_id = |id: &str| {
        data.columns
            .iter()
            .position(|c| c.field_id.as_deref().is_some_and(|f| f.ends_with(id)))
    };
    let own = data
        .columns
        .iter()
        .position(|c| c.field_id.as_deref() == Some(order.using.as_str()));
    let names_values = (by_id(MEASURE_NAMES), by_id(MEASURE_VALUES));
    let member = |row: &[DataValue]| -> Option<String> {
        let mut key = Vec::new();
        for column in std::iter::once(header_column).chain(enclosing.iter().map(|(_, c)| *c)) {
            key.push(value(&row.get(column)?.value, QueryFieldType::String));
        }
        Some(Value::from(key).to_string())
    };
    let mut values: BTreeMap<String, Value> = BTreeMap::new();
    for row in &data.rows {
        let cell = match (own, names_values) {
            (Some(c), _) => row.get(c),
            (None, (Some(names), Some(measure))) => match row.get(names).map(|cell| &cell.value) {
                Some(NativeValue::String(name)) if *name == order.using => row.get(measure),
                _ => continue,
            },
            _ => return None,
        };
        let cell = value(&cell?.value, QueryFieldType::Number);
        match values.entry(member(row)?) {
            Entry::Vacant(entry) => {
                entry.insert(cell);
            }
            Entry::Occupied(entry) if *entry.get() != cell => {
                return None;
            }
            Entry::Occupied(_) => {}
        }
    }
    data.rows
        .iter()
        .map(|row| values.get(&member(row)?).cloned())
        .collect()
}

/// The end of the reference Tableau's data names `Measure Names` by.
const MEASURE_NAMES: &str = "[:Measure Names]";

/// The end of the reference Tableau's data names `Measure Values` by.
const MEASURE_VALUES: &str = "[Multiple Values]";

/// The value Tableau opened a parameter on, as the fixture of the parameter's opening query:
/// the capture's parameter of caption `caption`, one row of one column. Without a capture, or
/// with no parameter or several of that caption, the fixture has no rows and says why: the app
/// then opens the parameter refused, as it does on a live answer of no row.
pub fn opening_fixture(
    capture: Option<&OracleCapture>,
    query: &str,
    caption: &str,
    column: &str,
    value_type: QueryFieldType,
) -> Fixture {
    let mut fixture = Fixture {
        query: query.to_owned(),
        scenario: None,
        dax: None,
        columns: vec![column.to_owned()],
        rows: Vec::new(),
        missing: None,
        missing_columns: Vec::new(),
        unjudged: None,
    };
    let missing = |reason, message: String| NotEvaluable { reason, message };
    let Some(capture) = capture else {
        fixture.missing = Some(missing(
            NotEvaluableReason::ScenarioNotFound,
            "no capture was given".to_owned(),
        ));
        return fixture;
    };
    let mut named = capture.parameters.iter().filter(|p| p.name == caption);
    match (named.next(), named.next()) {
        (Some(parameter), None) => {
            fixture.rows = vec![vec![value(&parameter.current.value, value_type)]];
        }
        (None, _) => {
            fixture.missing = Some(missing(
                NotEvaluableReason::StateNotCaptured,
                format!("the capture has no parameter `{caption}`"),
            ));
        }
        (Some(_), Some(_)) => {
            fixture.missing = Some(missing(
                NotEvaluableReason::StateNotCaptured,
                format!("the capture has several parameters `{caption}`"),
            ));
        }
    }
    fixture
}

/// The members Tableau listed in a filter control as the dashboard opens, as the fixture of the
/// query that lists them: the capture's first scenario, the worksheet's filter on `field`, its
/// database or relevant domain. Absent from the capture (it was made without domains, or the
/// filter's state was not read), the fixture has no rows and says why: the control then lists the
/// members its states name, as an app without the query does.
pub fn domain_fixture(
    capture: Option<&OracleCapture>,
    query: &str,
    worksheet: &str,
    field: &str,
    database: bool,
    column: &str,
    value_type: QueryFieldType,
) -> Fixture {
    let mut fixture = Fixture {
        query: query.to_owned(),
        scenario: None,
        dax: None,
        columns: vec![column.to_owned()],
        rows: Vec::new(),
        missing: None,
        missing_columns: Vec::new(),
        unjudged: None,
    };
    match domain_members(capture, worksheet, field, database) {
        Ok(values) => {
            fixture.rows = values
                .iter()
                .map(|v| vec![value(&v.value, value_type)])
                .collect();
        }
        Err(missing) => fixture.missing = Some(missing),
    }
    fixture
}

fn domain_members<'c>(
    capture: Option<&'c OracleCapture>,
    worksheet: &str,
    field: &str,
    database: bool,
) -> Result<&'c [DataValue], NotEvaluable> {
    let missing = |reason, message: String| NotEvaluable { reason, message };
    let scenario = capture.and_then(|c| c.scenarios.first()).ok_or_else(|| {
        missing(
            NotEvaluableReason::ScenarioNotFound,
            "no capture with a scenario was given".to_owned(),
        )
    })?;
    let not_captured = |message: String| missing(NotEvaluableReason::StateNotCaptured, message);
    let filters = scenario
        .state
        .filters
        .iter()
        .find(|f| f.worksheet == worksheet)
        .ok_or_else(|| not_captured(format!("the capture has no filters of `{worksheet}`")))?;
    let FilterCapture::Captured { filters } = &filters.filters else {
        return Err(not_captured(format!(
            "the filters of `{worksheet}` were not captured"
        )));
    };
    let filter = filters
        .iter()
        .find(|f| f.field_id.as_deref() == Some(field))
        .ok_or_else(|| not_captured(format!("the capture has no filter on `{field}`")))?;
    let domains = filter.domains.as_ref().ok_or_else(|| {
        not_captured(
            "the filter's domains were not captured (take the capture again without --no-domains)"
                .to_owned(),
        )
    })?;
    let domain = if database {
        &domains.database
    } else {
        &domains.relevant
    };
    match domain {
        DomainCapture::Captured {
            values: Some(values),
            ..
        } => Ok(values),
        DomainCapture::Captured { values: None, .. } => Err(not_captured(
            "the captured domain has no members".to_owned(),
        )),
        DomainCapture::Failed(failure) => {
            Err(not_captured(format!("the domain was not read: {failure}")))
        }
    }
}

/// A captured value as the executor returns it: dates as ISO 8601 without a zone, booleans as
/// `True`/`False` text in string fields (as Tableau and DAX write them), non-finite numbers as
/// null.
fn value(native: &NativeValue, value_type: QueryFieldType) -> Value {
    match native {
        NativeValue::Null | NativeValue::NonFinite { .. } => Value::Null,
        NativeValue::Boolean(b) if value_type == QueryFieldType::String => {
            Value::String(if *b { "True" } else { "False" }.to_owned())
        }
        NativeValue::Boolean(b) => Value::Bool(*b),
        NativeValue::Number(n) => Value::Number(n.clone()),
        NativeValue::String(s) => Value::String(s.clone()),
        NativeValue::Date { date } => Value::String(format!("{date}T00:00:00")),
        NativeValue::DateTime { date_time } => Value::String(date_time.clone()),
    }
}

/// A comparable cell as the native value it was read from.
fn native(cell: &Cell) -> NativeValue {
    match cell {
        Cell::Null => NativeValue::Null,
        Cell::Boolean(b) => NativeValue::Boolean(*b),
        Cell::Integer(i) => NativeValue::Number((*i).into()),
        Cell::Real(r) => {
            serde_json::Number::from_f64(*r).map_or(NativeValue::Null, NativeValue::Number)
        }
        Cell::Text(s) => NativeValue::String(s.clone()),
        Cell::Date { date } => NativeValue::Date { date: date.clone() },
        Cell::DateTime { date_time } => NativeValue::DateTime {
            date_time: date_time.clone(),
        },
        Cell::NonFinite { non_finite } => NativeValue::NonFinite {
            non_finite: *non_finite,
        },
    }
}

#[cfg(test)]
mod tests {
    use rfm_ir::NodeKind;
    use rfm_ir::oracle::{Column, DataValue};

    use super::*;

    #[test]
    fn converts_values() {
        let date = NativeValue::Date {
            date: "2024-01-31".into(),
        };
        assert_eq!(
            value(&date, QueryFieldType::Date),
            Value::String("2024-01-31T00:00:00".into())
        );
        assert_eq!(
            value(&NativeValue::Boolean(true), QueryFieldType::String),
            Value::String("True".into())
        );
        assert_eq!(
            value(&NativeValue::Null, QueryFieldType::Number),
            Value::Null
        );
    }

    #[test]
    fn lists_rows_in_the_order_of_the_query() {
        let field = |key: &str, value_type, role| QueryField {
            key: key.into(),
            instance: NodeId::root(NodeKind::new("ci"), key),
            tableau_id: format!("[ds].[{key}]"),
            column: key.into(),
            value_type,
            role,
            title: key.into(),
            tableau_format: None,
            tableau_format_precision: None,
            column_format: None,
            date_bin: None,
            real: false,
            date_time: false,
            aliases: Vec::new(),
            automatic_format: false,
        };
        let fields = [
            field("sales", QueryFieldType::Number, QueryFieldRole::Measure),
            field("region", QueryFieldType::String, QueryFieldRole::Dimension),
            field("month", QueryFieldType::Number, QueryFieldRole::Dimension),
        ];
        let cell = |v: NativeValue| DataValue::new(v, "");
        let number = |n: i64| cell(NativeValue::Number(n.into()));
        let text = |s: &str| cell(NativeValue::String(s.into()));
        let data = SummaryData {
            columns: ["sales", "region", "month"]
                .iter()
                .map(|k| Column {
                    field_name: (*k).into(),
                    field_id: Some(format!("[ds].[{k}]")),
                    data_type: if *k == "region" { "string" } else { "int" }.into(),
                })
                .collect(),
            row_count: 5,
            rows: vec![
                vec![number(1), text("west"), number(10)],
                vec![number(2), text("East"), number(2)],
                vec![number(3), text("East"), number(10)],
                vec![number(4), cell(NativeValue::Null), number(1)],
                vec![number(5), text("Central"), number(1)],
            ],
            row_limit: None,
        };
        let (fixture, _) = fixture(
            "q",
            &NodeId::root(NodeKind::new("ws"), "sheet"),
            &fields,
            Ok(&data),
            None,
            &[],
            &Unlisted::default(),
        );
        // Blanks first, text regardless of case, numbers by value: as `ORDER BY [region], [month]`.
        let sales: Vec<Value> = fixture.rows.iter().map(|r| r[0].clone()).collect();
        assert_eq!(sales, [4, 5, 2, 3, 1].map(Value::from));
    }

    /// A workbook may name an instance with one type and declare another; Tableau's data names it
    /// by the declared type. Only one column without the suffix is a match.
    #[test]
    fn finds_a_column_named_by_another_type() {
        let field = QueryField {
            key: "kpi".into(),
            instance: NodeId::root(NodeKind::new("ci"), "kpi"),
            tableau_id: "[ds].[usr:Kpi:ok]".into(),
            column: "kpi".into(),
            value_type: QueryFieldType::String,
            role: QueryFieldRole::Measure,
            title: "kpi".into(),
            tableau_format: None,
            tableau_format_precision: None,
            column_format: None,
            date_bin: None,
            real: false,
            date_time: false,
            aliases: Vec::new(),
            automatic_format: false,
        };
        let data = |ids: &[&str]| SummaryData {
            columns: ids
                .iter()
                .map(|id| Column {
                    field_name: (*id).into(),
                    field_id: Some((*id).into()),
                    data_type: "bool".into(),
                })
                .collect(),
            row_count: 0,
            rows: Vec::new(),
            row_limit: None,
        };
        let found = |ids: &[&str]| source_column(&data(ids), &field);
        assert_eq!(found(&["[ds].[none:G:nk]", "[ds].[usr:Kpi:ok]"]), Some(1));
        assert_eq!(found(&["[ds].[none:G:nk]", "[ds].[usr:Kpi:nk]"]), Some(1));
        assert_eq!(found(&["[ds].[usr:Kpi:nk]", "[ds].[usr:Kpi:qk]"]), None);
        assert_eq!(found(&["[ds].[usr:Kpi2:nk]"]), None);
    }

    /// Two layers share a card measure that Tableau's summary data leaves null on the second
    /// layer's rows (layer padding). A hover confirms the listing value on one column, so its
    /// cells hold it; no hover shows the other, so its cells are listed, by sorted row, with G1's
    /// cause.
    #[test]
    fn fills_confirmed_layer_padding_and_lists_the_unconfirmed() {
        let field = |key: &str, value_type, role| QueryField {
            key: key.into(),
            instance: NodeId::root(NodeKind::new("ci"), key),
            tableau_id: format!("[ds].[{key}]"),
            column: key.into(),
            value_type,
            role,
            title: key.into(),
            tableau_format: None,
            tableau_format_precision: None,
            column_format: None,
            date_bin: None,
            real: false,
            date_time: false,
            aliases: Vec::new(),
            automatic_format: false,
        };
        let fields = [
            field("week", QueryFieldType::Number, QueryFieldRole::Dimension),
            field("shown", QueryFieldType::Number, QueryFieldRole::Measure),
            field("hidden", QueryFieldType::Number, QueryFieldRole::Measure),
        ];
        let number = |n: i64| DataValue::new(NativeValue::Number(n.into()), "");
        let null = || DataValue::new(NativeValue::Null, "");
        let data = SummaryData {
            columns: ["week", "shown", "hidden"]
                .iter()
                .map(|k| Column {
                    field_name: (*k).into(),
                    field_id: Some(format!("[ds].[{k}]")),
                    data_type: "int".into(),
                })
                .collect(),
            row_count: 4,
            rows: vec![
                vec![number(2), null(), null()],
                vec![number(2), number(7), number(70)],
                vec![number(1), null(), null()],
                vec![number(1), number(5), number(50)],
            ],
            row_limit: None,
        };
        let padding = |column: usize, listed: [i64; 2], agreeing: u64| layer_null::Field {
            column,
            layer: 1,
            layer_measure: "m".into(),
            tag: Cell::Null,
            rows: vec![0, 2],
            listed: listed.iter().map(|n| Some(Cell::Integer(*n))).collect(),
            agreeing,
            disagreeing: 0,
        };
        let (fixture, _) = fixture(
            "q",
            &NodeId::root(NodeKind::new("ws"), "sheet"),
            &fields,
            Ok(&data),
            None,
            &[padding(1, [7, 5], 1), padding(2, [70, 50], 0)],
            &Unlisted::default(),
        );
        let column =
            |i: usize| -> Vec<Value> { fixture.rows.iter().map(|r| r[i].clone()).collect() };
        // Sorted by week: Tableau's rows 2, 3, 0, 1.
        assert_eq!(column(1), [5, 5, 7, 7].map(Value::from));
        assert_eq!(
            column(2),
            [Value::Null, Value::from(50), Value::Null, Value::from(70)]
        );
        let unjudged = fixture.unjudged.as_ref().expect("the unconfirmed cells");
        assert_eq!(
            unjudged.cells,
            BTreeMap::from([("hidden".to_owned(), vec![0, 2])])
        );
        assert!(unjudged.cause.contains("`[ds].[hidden]` on layer 1"));
        assert!(fixture.unjudged_rows("shown").is_empty());
    }

    /// A header sorted by a measure the view shows only among `Measure Values`: the rows whose
    /// `Measure Names` is that measure give each member's order value, on every row of the
    /// member, as the query returns it. Where the data does not give it for every member, or
    /// gives it per row of a finer grouping, the column stays null and is listed as missing.
    #[test]
    fn fills_an_order_value_the_data_holds_for_every_member() {
        let field = |key: &str, id: &str, role| QueryField {
            key: key.into(),
            instance: NodeId::root(NodeKind::new("ci"), key),
            tableau_id: id.into(),
            column: key.into(),
            value_type: QueryFieldType::Number,
            role,
            title: key.into(),
            tableau_format: None,
            tableau_format_precision: None,
            column_format: None,
            date_bin: None,
            real: false,
            date_time: false,
            aliases: Vec::new(),
            automatic_format: false,
        };
        let dimension = QueryFieldRole::Dimension;
        let fields = [
            field("travel", "[ds].[none:T:nk]", dimension),
            field("measureNames", "[ds].[:Measure Names]", dimension),
            field(
                "measureValues",
                "[ds].[Multiple Values]",
                QueryFieldRole::Measure,
            ),
            field("order", "", QueryFieldRole::Measure),
        ];
        let text = |s: &str| DataValue::new(NativeValue::String(s.into()), "");
        let number = |n: i64| DataValue::new(NativeValue::Number(n.into()), "");
        let data = |rows: Vec<Vec<DataValue>>| SummaryData {
            columns: [
                "[ds].[:Measure Names]",
                "[ds].[none:T:nk]",
                "[ds].[Multiple Values]",
            ]
            .iter()
            .map(|id| Column {
                field_name: (*id).into(),
                field_id: Some((*id).into()),
                data_type: "string".into(),
            })
            .collect(),
            row_count: rows.len() as u64,
            rows,
            row_limit: None,
        };
        let order = [OrderSource {
            key: "order".into(),
            header: "travel".into(),
            enclosing: Vec::new(),
            using: "[ds].[usr:B:qk]".into(),
        }];
        let unlisted = Unlisted {
            keys: &["order".to_owned()],
            orders: &order,
        };
        let filled = |fields: &[QueryField], rows: Vec<Vec<DataValue>>| {
            let (fixture, _) = fixture(
                "q",
                &NodeId::root(NodeKind::new("ws"), "sheet"),
                fields,
                Ok(&data(rows)),
                None,
                &[],
                &unlisted,
            );
            let order = fields.iter().position(|f| f.key == "order").unwrap();
            let values: Vec<Value> = fixture.rows.iter().map(|r| r[order].clone()).collect();
            (values, fixture.missing_columns)
        };
        let rows = || {
            vec![
                vec![text("[ds].[usr:A:qk]"), text("x"), number(1)],
                vec![text("[ds].[usr:A:qk]"), text("y"), number(2)],
                vec![text("[ds].[usr:B:qk]"), text("x"), number(30)],
                vec![text("[ds].[usr:B:qk]"), text("y"), number(40)],
            ]
        };
        // Sorted by travel, then Measure Names.
        assert_eq!(
            filled(&fields, rows()),
            ([30, 30, 40, 40].map(Value::from).to_vec(), Vec::new())
        );
        let missing = (vec![Value::Null; 3], vec!["order".to_owned()]);
        let mut no_y = rows();
        no_y.pop();
        assert_eq!(filled(&fields, no_y), missing);
        let mut finer = fields.to_vec();
        finer.insert(0, field("region", "[ds].[none:R:nk]", dimension));
        assert_eq!(filled(&finer, rows()).0, vec![Value::Null; 4]);
    }

    fn grain(group_by: &[&str], measures: &[&str]) -> Grain {
        Grain {
            panes: Vec::new(),
            group_by: group_by.iter().map(|s| (*s).to_owned()).collect(),
            measures: measures.iter().map(|s| (*s).to_owned()).collect(),
            named: None,
        }
    }

    /// Attributes rows of columns `@grain, ...columns` and returns each row's grain.
    fn attributed(columns: &[&str], rows: &[Value], grains: &[Grain]) -> (Vec<Value>, usize) {
        let mut fixture = Fixture {
            query: "q".into(),
            scenario: None,
            dax: None,
            columns: std::iter::once("@grain")
                .chain(columns.iter().copied())
                .map(str::to_owned)
                .collect(),
            rows: rows
                .iter()
                .map(|row| {
                    std::iter::once(Value::Null)
                        .chain(row.as_array().unwrap().iter().cloned())
                        .collect()
                })
                .collect(),
            missing: None,
            missing_columns: Vec::new(),
            unjudged: None,
        };
        let unattributed = attribute(&mut fixture, 0, grains);
        (
            fixture.rows.iter().map(|r| r[0].clone()).collect(),
            unattributed,
        )
    }

    #[test]
    fn attributes_a_row_to_the_grain_whose_columns_it_has() {
        let grains = [grain(&["region"], &["sales"]), grain(&[], &["total"])];
        let rows = [
            serde_json::json!(["East", 10, null]),
            serde_json::json!(["West", null, null]),
            serde_json::json!([null, null, 30]),
        ];
        let (got, unattributed) = attributed(&["region", "sales", "total"], &rows, &grains);
        // A null measure at the finer grain is still that grain's row: its grouping value says so.
        assert_eq!(
            got,
            [
                serde_json::json!(1),
                serde_json::json!(1),
                serde_json::json!(2)
            ]
        );
        assert_eq!(unattributed, 0);
    }

    #[test]
    fn leaves_a_row_that_fits_no_grain_or_two_unattributed() {
        let grains = [
            grain(&["region"], &["sales"]),
            grain(&["segment"], &["sales"]),
        ];
        let rows = [
            serde_json::json!(["East", "Retail", 10]),
            serde_json::json!([null, null, 10]),
            serde_json::json!(["East", null, 10]),
        ];
        let (got, unattributed) = attributed(&["region", "segment", "sales"], &rows, &grains);
        assert_eq!(got, [Value::Null, Value::Null, serde_json::json!(1)]);
        assert_eq!(unattributed, 2);
    }

    /// Layers of Measure Names that share their grouping and a card measure: a row whose own
    /// measures are both null fits either grain by its columns, and its Measure Names cell says
    /// which, as the query's grain field does.
    #[test]
    fn attributes_a_row_by_the_measure_names_of_its_layer() {
        let named = |tag: &str, own: &str| Grain {
            named: Some(("names".to_owned(), tag.to_owned())),
            ..grain(&["week"], &[own, "card"])
        };
        let grains = [named("A", "a"), named("B", "b")];
        let rows = [
            serde_json::json!(["w1", "A", null, null, 5]),
            serde_json::json!(["w1", "B", null, 3, 5]),
            serde_json::json!(["w2", "B", null, null, 6]),
        ];
        let (got, unattributed) = attributed(&["week", "names", "a", "b", "card"], &rows, &grains);
        assert_eq!(
            got,
            [
                serde_json::json!(1),
                serde_json::json!(2),
                serde_json::json!(2)
            ]
        );
        assert_eq!(unattributed, 0);
        let unnamed = [
            grain(&["week"], &["a", "card"]),
            grain(&["week"], &["b", "card"]),
        ];
        let (_, unattributed) = attributed(&["week", "names", "a", "b", "card"], &rows, &unnamed);
        assert_eq!(unattributed, 2);
    }

    #[test]
    fn opens_on_the_value_the_capture_gives_or_says_why_not() {
        let capture: OracleCapture = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/golden/capture.json"
        )))
        .unwrap();
        let caption = capture.parameters[0].name.clone();
        let got = opening_fixture(Some(&capture), "o", &caption, "[v]", QueryFieldType::String);
        assert_eq!(got.dax, None);
        assert_eq!(got.columns, ["[v]"]);
        assert_eq!(got.rows.len(), 1);
        assert!(got.missing.is_none());
        let absent = opening_fixture(Some(&capture), "o", "none", "[v]", QueryFieldType::String);
        assert!(absent.rows.is_empty());
        assert_eq!(
            absent.missing.map(|m| m.reason),
            Some(NotEvaluableReason::StateNotCaptured)
        );
        let uncaptured = opening_fixture(None, "o", &caption, "[v]", QueryFieldType::String);
        assert_eq!(
            uncaptured.missing.map(|m| m.reason),
            Some(NotEvaluableReason::ScenarioNotFound)
        );
    }

    #[test]
    fn gives_the_kth_of_identical_rows_to_the_kth_copy() {
        let grains = [
            grain(&["region"], &["sales"]),
            grain(&["region"], &["sales"]),
        ];
        let rows = [
            serde_json::json!(["East", 10]),
            serde_json::json!(["West", 20]),
            serde_json::json!(["East", 10]),
            serde_json::json!(["West", 20]),
            serde_json::json!(["North", 5]),
        ];
        let (got, unattributed) = attributed(&["region", "sales"], &rows, &grains);
        // A row listed once for two copies cannot say which copy it belongs to.
        assert_eq!(
            got,
            [
                serde_json::json!(1),
                serde_json::json!(1),
                serde_json::json!(2),
                serde_json::json!(2),
                Value::Null
            ]
        );
        assert_eq!(unattributed, 1);
    }

    /// A table of two measures by segment with a grand total row: the total's fixture holds the
    /// two cells whose segment reads `%all%`, each the number its text shows; members' cells and
    /// a corner cell (every dimension `%all%`) are not the total's.
    #[test]
    fn reads_a_grand_total_from_the_cells_tableau_drew() {
        let field = |key: &str, id: &str, value_type, role| QueryField {
            key: key.into(),
            instance: NodeId::root(NodeKind::new("ci"), key),
            tableau_id: id.into(),
            column: key.into(),
            value_type,
            role,
            title: key.into(),
            tableau_format: None,
            tableau_format_precision: None,
            column_format: None,
            date_bin: None,
            real: false,
            date_time: false,
            aliases: Vec::new(),
            automatic_format: false,
        };
        let fields = [
            field(
                "names",
                "[ds].[:Measure Names]",
                QueryFieldType::String,
                QueryFieldRole::Dimension,
            ),
            field(
                "values",
                "[ds].[Multiple Values]",
                QueryFieldType::Number,
                QueryFieldRole::Measure,
            ),
        ];
        let segment = "[ds].[none:Segment:nk]";
        let mark = |text: &str, values: Value| {
            serde_json::json!({
                "layer": "text", "tuple": 1, "pane": [0, 0],
                "rect": { "x": 0.0, "y": 0.0, "width": 10.0, "height": 10.0 },
                "lines": [{ "runs": [{ "text": text, "origin": { "x": 0.0, "y": 0.0 }, "style": 0 }] }],
                "values": values,
            })
        };
        let cells = |member: &str, measure: &str| serde_json::json!([{ "column": 0, "value": member }, { "column": 1, "value": measure }]);
        let evidence = |marks: Vec<Value>| -> EvidenceCapture {
            serde_json::from_value(serde_json::json!({
                "schemaVersion": 2,
                "viewUrl": "https://tableau.example/views/Orders/Overview",
                "provenance": { "capturedAt": "", "browser": { "name": "", "version": "", "userAgent": "" },
                                "harnessVersion": "", "embeddingApi": "" },
                "viewport": { "width": 1000, "height": 800 },
                "fonts": { "status": "captured", "value": [] },
                "scenarios": [{ "id": "default", "totalMs": 0, "sheets": [{
                    "name": "Board", "sheetType": "dashboard",
                    "zones": [{ "id": 7, "kind": "viz", "worksheet": "Table",
                                "rect": { "x": 0.0, "y": 0.0, "width": 100.0, "height": 100.0 } }],
                    "labels": { "status": "captured", "value": [{ "zone": 7, "labels": {
                        "status": "captured",
                        "value": {
                            "columns": [
                                { "fieldName": "Segment", "fieldId": segment, "dataType": "string" },
                                { "fieldName": "Measure Names", "fieldId": "[ds].[:Measure Names]", "dataType": "string" },
                            ],
                            "marks": marks,
                        },
                    } }] },
                }] }],
                "timings": { "firstInteractiveMs": 0, "loadAttempts": 1, "totalMs": 0 },
            }))
            .expect("evidence capture")
        };
        let total = |marks: Vec<Value>| {
            total_fixture(
                Some(&evidence(marks)),
                "q-total-rows",
                "Table",
                &fields,
                &[segment],
            )
        };
        let drawn = total(vec![
            mark("36,445", cells("Retail", "[ds].[sum:Profit:qk]")),
            mark("178,592", cells("%all%", "[ds].[sum:Profit:qk]")),
            mark("$1.4M", cells("%all%", "[ds].[sum:Sales:qk]")),
            mark("12.5%", cells("%all%", "[ds].[agg:Margin:qk]")),
            mark("9", cells("%all%", "%all%")),
        ]);
        assert_eq!(drawn.missing, None);
        assert_eq!(
            serde_json::Value::from(drawn.rows),
            serde_json::json!([
                ["[ds].[sum:Profit:qk]", 178_592.0],
                ["[ds].[sum:Sales:qk]", 1_400_000.0],
                ["[ds].[agg:Margin:qk]", 0.125],
            ])
        );

        // No total cell, or one whose text is not a number: no rows, and why.
        let none = total(vec![mark(
            "36,445",
            cells("Retail", "[ds].[sum:Profit:qk]"),
        )]);
        let why = none.missing.expect("not captured");
        assert_eq!(why.reason, NotEvaluableReason::DataNotCaptured);
        assert!(
            why.message.contains("holds no total cell"),
            "{}",
            why.message
        );
        assert!(none.rows.is_empty());
        let word = total(vec![mark("n/a", cells("%all%", "[ds].[sum:Profit:qk]"))]);
        assert!(word.missing.is_some() && word.rows.is_empty());
        let absent = total_fixture(None, "q", "Table", &fields, &[segment]);
        assert!(absent.missing.is_some());
    }

    #[test]
    fn reads_the_number_a_cell_shows() {
        assert_eq!(shown_number("1,359,501"), Some(1_359_501.0));
        assert_eq!(shown_number("$1.4M"), Some(1_400_000.0));
        assert_eq!(shown_number("US$1.25K"), Some(1250.0));
        assert_eq!(shown_number("12.5%"), Some(0.125));
        assert_eq!(shown_number("(3,200)"), Some(-3200.0));
        assert_eq!(shown_number("-0.07"), Some(-0.07));
        assert_eq!(shown_number("Total"), None);
        assert_eq!(shown_number(""), None);
    }
}
