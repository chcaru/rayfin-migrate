//! The layer-null rule: an oracle Null that Tableau's hovers show as a value.
//!
//! On a worksheet with several measures on one axis shelf, Tableau draws one marks layer per
//! measure and its summary data holds one row per mark per layer. A field on the marks card for
//! all layers can come out Null on every row of one layer while filled on another's
//! ([`LayerNullField`]); hovering a mark of the Null layer then shows the value the other
//! layer's row holds for the same mark. The summary data simplifies; the hover is what a viewer
//! sees.
//!
//! So such a cell is matched by a candidate value only when hovers on that layer confirm the
//! rule on this worksheet: at least one hover on the layer shows the field, and every one that
//! does shows the listing layer's value for its mark. The candidate must then hold the listing
//! layer's value on every row of the layer (the cells are accepted on the hover's evidence and
//! counted apart). Without such a hover, candidate values there are not judged: they are left out
//! of the comparison, and a worksheet whose judged cells all match is not evaluable rather than
//! passed, because equality with the listing layer's value proves nothing about what Tableau
//! draws. A candidate Null there equals the summary data's Null, as always. A hover that shows
//! another value leaves the cells as the summary data has them.

use std::collections::BTreeMap;

use rfm_ir::gates::{
    CandidateTable, Cell, ColumnMapping, LayerNullCells, LayerNullVerdict, NotEvaluable,
    NotEvaluableReason,
};
use rfm_ir::oracle::{
    Column, DataCapture, EvidenceCapture, HoveredMark, LayerNullField, OracleCapture, SummaryData,
};

use super::OracleTable;
use super::plan::{named, oracle_id};
use crate::oracle::layers::layer_null_fields;

/// The field id suffix of Tableau's `Measure Names` pseudo-field.
const MEASURE_NAMES_ID: &str = "[:Measure Names]";

/// Derivations of a field identifier that aggregate (`sum` in `[ds].[sum:Sales:qk]`): such a
/// column is a mark's value, not part of what identifies the mark.
const AGGREGATIONS: [&str; 16] = [
    "sum", "avg", "min", "max", "cnt", "ctd", "attr", "med", "std", "stp", "var", "vrp", "usr",
    "agg", "pcto", "pcdf",
];

/// What the hovers say about one flagged column on one layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    /// A hover on the layer shows the field, and every such hover shows the listing value.
    Confirmed,
    /// No hover on the layer shows the field.
    Unconfirmed,
    /// A hover on the layer shows another value, or a mark no row of the layer has.
    Contradicted,
}

/// One flagged column on one layer, prepared for the comparison.
#[derive(Debug, Clone, PartialEq)]
pub struct Field {
    /// The oracle column.
    pub column: usize,
    /// The layer, in shelf order.
    pub layer: u32,
    /// The layer's measure identifier.
    pub layer_measure: String,
    /// The `Measure Names` cell of the layer's rows.
    pub tag: Cell,
    /// The oracle rows of the layer.
    pub rows: Vec<usize>,
    /// Per row of `rows`, the value another layer's row of the same mark holds.
    pub listed: Vec<Option<Cell>>,
    /// Hovers on the layer showing the listing value.
    pub agreeing: u64,
    /// Hovers on the layer showing another value, or a mark no row of the layer has.
    pub disagreeing: u64,
}

impl Field {
    /// What the hovers on the layer say.
    #[must_use]
    pub const fn status(&self) -> Status {
        if self.disagreeing > 0 {
            Status::Contradicted
        } else if self.agreeing > 0 {
            Status::Confirmed
        } else {
            Status::Unconfirmed
        }
    }

    /// The report entry, with the verdict.
    pub(super) fn cells(
        &self,
        columns: &[Column],
        candidate_values: u64,
        verdict: LayerNullVerdict,
    ) -> LayerNullCells {
        LayerNullCells {
            column: oracle_id(&columns[self.column]).to_owned(),
            layer: self.layer,
            layer_measure: self.layer_measure.clone(),
            cells: self.rows.len() as u64,
            listed: self.listed.iter().filter(|value| value.is_some()).count() as u64,
            hovers_agreeing: self.agreeing,
            hovers_disagreeing: self.disagreeing,
            candidate_values,
            verdict,
        }
    }
}

/// The flagged columns of a worksheet's summary data in a scenario, with what the evidence's
/// hovers on their layers show. Empty when the worksheet has none.
///
/// The capture's `layerNullFields` lists them; a capture taken before it did is judged by the
/// same function from its summary data and visual specification.
///
/// This is the one reading of which cells are padding for every gate that compares Tableau's
/// summary data with rows that fill them (G1 here, G4a and the live-data check beside it): `data`
/// must be the capture's own, as [`super::oracle_summary`] returns it (a copy matches no visit and
/// reads as having no flagged field). A gate then compares a [`Status::Confirmed`] field's cells
/// with the listing layer's values ([`listed_rows`]), leaves an [`Status::Unconfirmed`] field's
/// cells out of the comparison and, when everything it judged matches, says not judged with
/// [`unconfirmed`]'s cause; a [`Status::Contradicted`] field's cells stay as Tableau lists them.
///
/// Evidence of another view than the capture's shows nothing here: its hovers are of other marks,
/// so every gate that reads the rule refuses them alike, whichever path gave it the evidence.
#[must_use]
pub fn fields(
    capture: &OracleCapture,
    evidence: Option<&EvidenceCapture>,
    scenario: &str,
    worksheet: &str,
    data: &SummaryData,
) -> Vec<Field> {
    let Some(flagged) = flagged(capture, scenario, worksheet, data) else {
        return Vec::new();
    };
    let Some(names) = data.columns.iter().position(is_measure_names) else {
        return Vec::new();
    };
    let columns: Vec<usize> = flagged
        .iter()
        .filter_map(|field| column_of(&data.columns, field))
        .collect();
    let identity: Vec<usize> = (0..data.columns.len())
        .filter(|&index| index != names && !columns.contains(&index))
        .filter(|&index| identifies(&data.columns[index]))
        .collect();
    let cells: Vec<Vec<Cell>> = data
        .rows
        .iter()
        .map(|row| row.iter().map(|value| Cell::from(&value.value)).collect())
        .collect();
    let evidence = evidence.filter(|e| e.view_url == capture.source.view_url);
    let marks = hovered_marks(evidence, scenario, worksheet);
    let mut out = Vec::new();
    for field in &flagged {
        let Some(column) = column_of(&data.columns, field) else {
            continue;
        };
        let named_rows: Vec<usize> = (0..cells.len())
            .filter(|&row| cells[row][names] == Cell::Text(field.layer_measure.clone()))
            .collect();
        let (rows, tag) = if named_rows.is_empty() {
            // The layer no row names: its rows leave `Measure Names` Null.
            let unnamed: Vec<usize> = (0..cells.len())
                .filter(|&row| cells[row][names] == Cell::Null)
                .collect();
            (unnamed, Cell::Null)
        } else {
            (named_rows, Cell::Text(field.layer_measure.clone()))
        };
        if rows.is_empty() {
            continue;
        }
        let key = |row: usize| -> String {
            let identity: Vec<&Cell> = identity.iter().map(|&i| &cells[row][i]).collect();
            serde_json::to_string(&identity).unwrap_or_default()
        };
        let mut listing: BTreeMap<String, Vec<&Cell>> = BTreeMap::new();
        for row in (0..cells.len()).filter(|row| !rows.contains(row)) {
            if cells[row][column] != Cell::Null {
                listing
                    .entry(key(row))
                    .or_default()
                    .push(&cells[row][column]);
            }
        }
        let listed: Vec<Option<Cell>> = rows
            .iter()
            .map(|&row| match listing.get(&key(row)).map(Vec::as_slice) {
                Some([first, rest @ ..]) if rest.iter().all(|value| same(value, first)) => {
                    Some((*first).clone())
                }
                _ => None,
            })
            .collect();
        let mut prepared = Field {
            column,
            layer: field.layer,
            layer_measure: field.layer_measure.clone(),
            tag,
            rows,
            listed,
            agreeing: 0,
            disagreeing: 0,
        };
        let column_name = &data.columns[column].field_name;
        for mark in &marks {
            if !on_layer(mark, &prepared) {
                continue;
            }
            let Some(shown) = mark
                .values
                .iter()
                .filter(|value| value.field == *column_name)
                .map(|value| Cell::from(&value.value.value))
                .find(|value| *value != Cell::Null)
            else {
                continue;
            };
            // The mark's own identity; a hover whose values do not name it says nothing.
            let Some(mark_key) = identity
                .iter()
                .map(|&i| {
                    let name = &data.columns[i].field_name;
                    mark.values
                        .iter()
                        .find(|value| value.field == *name)
                        .map(|value| Cell::from(&value.value.value))
                })
                .collect::<Option<Vec<Cell>>>()
            else {
                continue;
            };
            let expected = prepared
                .rows
                .iter()
                .position(|&row| {
                    identity
                        .iter()
                        .zip(&mark_key)
                        .all(|(&i, value)| same(value, &cells[row][i]))
                })
                .filter(|_| !identity.is_empty() || prepared.rows.len() == 1)
                .and_then(|position| prepared.listed[position].as_ref());
            if expected.is_some_and(|expected| same(&shown, expected)) {
                prepared.agreeing += 1;
            } else {
                prepared.disagreeing += 1;
            }
        }
        out.push(prepared);
    }
    out
}

/// The oracle table with the listing layer's values in the cells of every confirmed field;
/// None when no cell changes.
pub(super) fn with_listed(table: &OracleTable, fields: &[Field]) -> Option<OracleTable> {
    listed_rows(&table.rows, fields).map(|rows| OracleTable {
        columns: table.columns.clone(),
        rows,
    })
}

/// Tableau's rows (native cells, in the summary data's row and column order) with the listing
/// layer's value in the cells of every confirmed field; None when no cell changes.
#[must_use]
pub fn listed_rows(rows: &[Vec<Cell>], fields: &[Field]) -> Option<Vec<Vec<Cell>>> {
    let mut out = rows.to_vec();
    let mut changed = false;
    for field in fields.iter().filter(|f| f.status() == Status::Confirmed) {
        for (&row, listed) in field.rows.iter().zip(&field.listed) {
            if let (Some(value), Some(cell)) = (
                listed,
                out.get_mut(row).and_then(|r| r.get_mut(field.column)),
            ) {
                *cell = value.clone();
                changed = true;
            }
        }
    }
    changed.then_some(out)
}

/// The cause a gate gives when every cell it judged matches but it left out the cells of
/// `fields` (unconfirmed fields whose cells the compared side fills): not evaluable,
/// [`NotEvaluableReason::LayerNullUnconfirmed`]. `columns` are the summary data's.
#[must_use]
pub fn unconfirmed(columns: &[Column], fields: &[&Field]) -> NotEvaluable {
    let named: Vec<String> = fields
        .iter()
        .map(|field| {
            format!(
                "`{}` on layer {}",
                oracle_id(&columns[field.column]),
                field.layer
            )
        })
        .collect();
    NotEvaluable {
        reason: NotEvaluableReason::LayerNullUnconfirmed,
        message: format!(
            "every judged cell matches, but the candidate holds values where the summary data has \
             Null on one marks layer ({}) and no hover on that layer shows what Tableau draws \
             there; equality with the other layer's value is not evidence",
            named.join(", ")
        ),
    }
}

/// Per field, the candidate cells on its layer that hold a value; and the candidate with those
/// of every unconfirmed field made Null, so that they are not judged (None when none is). A
/// field whose column or layer the candidate's mapping does not name counts none.
pub(super) fn candidate_values(
    candidate: &CandidateTable,
    mapping: &ColumnMapping,
    oracle: &[Column],
    fields: &[Field],
) -> (Vec<u64>, Option<CandidateTable>) {
    let Some(names) = oracle.iter().position(is_measure_names) else {
        return (vec![0; fields.len()], None);
    };
    let candidate_of = |column: usize| {
        mapping
            .columns
            .iter()
            .filter(|rule| rule.ignore.is_none())
            .find(|rule| named(oracle, &rule.oracle) == [column])
            .and_then(|rule| rule.candidate.as_deref())
            .and_then(|name| candidate.column_index(name))
    };
    let Some(candidate_names) = candidate_of(names) else {
        return (vec![0; fields.len()], None);
    };
    let mut counts = Vec::with_capacity(fields.len());
    let mut blanked: Option<CandidateTable> = None;
    for field in fields {
        let Some(column) = candidate_of(field.column) else {
            counts.push(0);
            continue;
        };
        let rows: Vec<usize> = (0..candidate.rows.len())
            .filter(|&row| {
                candidate.rows[row].get(candidate_names) == Some(&field.tag)
                    && candidate.rows[row]
                        .get(column)
                        .is_some_and(|cell| *cell != Cell::Null)
            })
            .collect();
        counts.push(rows.len() as u64);
        if field.status() == Status::Unconfirmed && !rows.is_empty() {
            let table = blanked.get_or_insert_with(|| candidate.clone());
            for row in rows {
                table.rows[row][column] = Cell::Null;
            }
        }
    }
    (counts, blanked)
}

/// Whether any worksheet of any scenario of the capture has a field the rule flags, read as
/// [`fields`] reads one: a run waits for the rendered view's hovers before filling a fixture
/// only then.
#[must_use]
pub fn any_flagged(capture: &OracleCapture) -> bool {
    capture
        .scenarios
        .iter()
        .flat_map(|scenario| &scenario.sheets)
        .flat_map(|sheet| &sheet.worksheets)
        .any(|visit| {
            !visit.layer_null_fields.is_empty()
                || match &visit.data {
                    DataCapture::Captured(data) => visit
                        .visual_specification
                        .as_ref()
                        .and_then(|spec| spec.captured())
                        .is_some_and(|spec| !layer_null_fields(data, spec).is_empty()),
                    DataCapture::Failed(_) => false,
                }
        })
}

/// The flagged fields of the worksheet visit whose summary data is `data`.
fn flagged(
    capture: &OracleCapture,
    scenario: &str,
    worksheet: &str,
    data: &SummaryData,
) -> Option<Vec<LayerNullField>> {
    let visit = capture
        .scenario(scenario)?
        .sheets
        .iter()
        .flat_map(|sheet| &sheet.worksheets)
        .find(|visit| {
            visit.name == worksheet
                && matches!(&visit.data, DataCapture::Captured(captured) if std::ptr::eq(captured, data))
        })?;
    let flagged = if visit.layer_null_fields.is_empty() {
        let spec = visit.visual_specification.as_ref()?.captured()?;
        layer_null_fields(data, spec)
    } else {
        visit.layer_null_fields.clone()
    };
    (!flagged.is_empty()).then_some(flagged)
}

/// The marks hovered on the worksheet in the scenario's evidence.
fn hovered_marks<'e>(
    evidence: Option<&'e EvidenceCapture>,
    scenario: &str,
    worksheet: &str,
) -> Vec<&'e HoveredMark> {
    let Some(evidence) = evidence else {
        return Vec::new();
    };
    evidence
        .scenarios
        .iter()
        .filter(|candidate| candidate.id == scenario)
        .flat_map(|scenario| &scenario.sheets)
        .filter_map(|sheet| sheet.tooltips.as_ref()?.captured())
        .flatten()
        .filter(|zone| zone.worksheet.as_deref() == Some(worksheet))
        .flat_map(|zone| &zone.hovers)
        .filter_map(|hover| hover.mark.as_ref())
        .collect()
}

/// Whether a hovered mark is on the field's layer: by the mark's `Measure Names`, or else by
/// its layer index.
fn on_layer(mark: &HoveredMark, field: &Field) -> bool {
    match mark
        .values
        .iter()
        .find(|value| value.field == "Measure Names")
    {
        Some(value) => Cell::from(&value.value.value) == field.tag,
        None => mark.layer == Some(field.layer),
    }
}

fn is_measure_names(column: &Column) -> bool {
    column
        .field_id
        .as_deref()
        .map_or(column.field_name == "Measure Names", |id| {
            id.ends_with(MEASURE_NAMES_ID)
        })
}

fn column_of(columns: &[Column], field: &LayerNullField) -> Option<usize> {
    columns.iter().position(|column| match &field.field_id {
        Some(id) => column.field_id.as_deref() == Some(id.as_str()),
        None => column.field_name == field.field_name,
    })
}

/// Whether a column identifies a mark: a dimension (its field identifier's derivation does not
/// aggregate), or a column without an identifier.
fn identifies(column: &Column) -> bool {
    let Some(id) = column.field_id.as_deref() else {
        return true;
    };
    if id.ends_with(":Measure Values]") {
        return false;
    }
    let field = id.rsplit("].[").next().unwrap_or(id);
    let field = field.trim_start_matches('[').trim_end_matches(']');
    match field.split(':').collect::<Vec<_>>().as_slice() {
        [derivation, _, _] => !AGGREGATIONS.contains(derivation),
        _ => true,
    }
}

/// Whether two native cells are the same value: equal, or a date and the same date at midnight,
/// or an integer and an equal real.
fn same(a: &Cell, b: &Cell) -> bool {
    if a == b {
        return true;
    }
    let midnight = |date: &str, date_time: &str| {
        date_time.strip_prefix(date).is_some_and(|time| {
            let time = time.strip_prefix('T').unwrap_or(time);
            time.strip_prefix("00:00:00")
                .is_some_and(|fraction| fraction.trim_start_matches('.').bytes().all(|b| b == b'0'))
        })
    };
    match (a, b) {
        (Cell::Date { date }, Cell::DateTime { date_time })
        | (Cell::DateTime { date_time }, Cell::Date { date }) => midnight(date, date_time),
        (Cell::Integer(i), Cell::Real(r)) | (Cell::Real(r), Cell::Integer(i)) => {
            #[allow(clippy::cast_precision_loss, reason = "an equality test")]
            let as_real = *i as f64;
            as_real == *r
        }
        _ => false,
    }
}
