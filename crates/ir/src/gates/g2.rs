//! Gate G2 (formats): the library's formatter, given each field's format as the generated app
//! carries it, reproduces the string Tableau wrote for every cell of its summary data.
//!
//! Tableau writes a summary cell in the default format of the field's column on its data source,
//! not in the worksheet's format. A field without one is written in Tableau's automatic format,
//! which is not what the views show; its cells are counted as not evaluable. A field whose
//! worksheet format is its column's is checked through the app's own query module as it is on
//! disk, so a format changed by hand fails the gate and is marked
//! [`G2Field::changed_by_hand`]; a field the worksheet formats otherwise is checked through the
//! library with the column's format.
//!
//! The summary data never shows the worksheet's own format, so with Tableau's rendered view the
//! values of the marks it hovered are checked too ([`G2Worksheet::marks`]): the view's text for
//! each value against the app's formatter for the field (its module's format; else, for a measure
//! or a real number, the library's automatic format over the field's values in the summary data;
//! else the type's default). A value whose text is only its raw value shows no format and is not
//! evaluable.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{AppNotEvaluable, GateOutcome};

/// The check name of a field's formats, for a failed check; the subject is the worksheet.
pub const G2_FORMAT_CHECK: &str = "format";

/// Gate G2 on a generated app.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct G2Report {
    /// Pass when every cell and hovered value checked is written as Tableau wrote it; fail when
    /// one is not or a module cannot be read; not evaluable when nothing could be checked.
    pub outcome: GateOutcome,
    /// Cells checked.
    pub cells: usize,
    /// Of which the app writes as Tableau did.
    pub agree: usize,
    /// Cells of fields not checked: written in Tableau's automatic format, or not read by the
    /// app's query.
    pub not_evaluable_cells: usize,
    /// Distinct values of hovered marks checked against the text of Tableau's rendered view.
    #[serde(default)]
    pub mark_values: usize,
    /// Of which the app writes as Tableau's view does.
    #[serde(default)]
    pub mark_agree: usize,
    /// Distinct hovered values not checked: their text is the raw value, or their field cannot be
    /// read.
    #[serde(default)]
    pub mark_not_evaluable: usize,
    /// Why no hovered value was read: no rendered view, or one that records no values of its
    /// hovered marks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub marks_not_evaluable: Option<String>,
    /// Why nothing was checked, when the outcome is not evaluable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_evaluable: Option<AppNotEvaluable>,
    /// Each captured worksheet, by name.
    #[serde(default)]
    pub worksheets: Vec<G2Worksheet>,
}

impl G2Report {
    /// The outcome of a report whose worksheets are known.
    #[must_use]
    pub fn outcome_of(cells: usize, agree: usize, worksheets: &[G2Worksheet]) -> GateOutcome {
        let failed = worksheets
            .iter()
            .any(|w| w.query.is_some() && w.failure.is_some());
        let marks = worksheets.iter().flat_map(|w| &w.marks);
        let (values, values_agree) = marks.fold((0, 0), |(n, a), m| (n + m.values, a + m.agree));
        if failed || agree < cells || values_agree < values {
            GateOutcome::Fail
        } else if cells + values == 0 {
            GateOutcome::NotEvaluable
        } else {
            GateOutcome::Pass
        }
    }

    /// The fields that fail: the subject (the worksheet) and a message for each, under the check
    /// [`G2_FORMAT_CHECK`].
    pub fn failures(&self) -> impl Iterator<Item = (&str, String)> {
        let unread = self
            .worksheets
            .iter()
            .filter(|w| w.query.is_some())
            .filter_map(|w| Some((w.worksheet.as_str(), w.failure.clone()?)));
        let marks =
            self.worksheets.iter().flat_map(|w| {
                w.marks.iter().filter(|m| m.agree < m.values).map(move |m| {
                let first = m.differences.first().map_or_else(String::new, |d| {
                    let place = if d.in_tooltip { " in its tooltip" } else { "" };
                    format!(", the first `{}` for Tableau's `{}`{place}", d.got, d.expected)
                });
                (
                    w.worksheet.as_str(),
                    format!(
                        "{}: {} of {} hovered values differ from the text of Tableau's view{first}",
                        m.field,
                        m.values - m.agree,
                        m.values
                    ),
                )
            })
            });
        unread
            .chain(marks)
            .chain(self.worksheets.iter().flat_map(|w| {
                w.fields.iter().filter(|f| f.agree < f.cells).map(move |f| {
                    let by_hand = if f.changed_by_hand {
                        " (its query module was changed by hand)"
                    } else {
                        ""
                    };
                    let first = f.differences.first().map_or_else(
                        || f.failure.clone().unwrap_or_default(),
                        |d| format!("`{}` for Tableau's `{}`", d.got, d.expected),
                    );
                    (
                        w.worksheet.as_str(),
                        format!(
                            "{}: {} of {} cells differ from Tableau's{by_hand}, the first {first}",
                            f.field,
                            f.cells - f.agree,
                            f.cells
                        ),
                    )
                })
            }))
    }
}

/// One captured worksheet.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct G2Worksheet {
    /// The worksheet's name.
    pub worksheet: String,
    /// The app's query for it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub query: Option<String>,
    /// Each column of the summary data.
    #[serde(default)]
    pub fields: Vec<G2Field>,
    /// Each field of the marks Tableau's rendered view hovered on the worksheet.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub marks: Vec<G2MarkField>,
    /// Why the worksheet could not be checked: no sheet or query in the app, or a query module
    /// that cannot be read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<String>,
}

impl G2Worksheet {
    /// Whether every checked cell and hovered value of the worksheet is written as Tableau wrote
    /// it.
    #[must_use]
    pub fn passes(&self) -> bool {
        (self.query.is_none() || self.failure.is_none())
            && self.fields.iter().all(|f| f.agree == f.cells)
            && self.marks.iter().all(|m| m.agree == m.values)
    }
}

/// Where the formatter a field was checked with came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum G2Source {
    /// The field's format in the app's query module.
    Module,
    /// The library, given the column's format.
    Library,
    /// Not checked: Tableau's automatic format.
    Automatic,
    /// Not checked: the app's query does not read the field.
    Absent,
}

/// One field of a worksheet's summary data.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct G2Field {
    /// The field as the summary data names it.
    pub field: String,
    /// The field's Tableau id.
    pub tableau_id: String,
    /// The query field's key, when the app's query reads the field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    /// The format Tableau wrote the cells in: the column's default format.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format: Option<String>,
    /// Where the formatter came from.
    pub source: G2Source,
    /// The query module differs from what the assembler writes.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub changed_by_hand: bool,
    /// Non-null cells checked.
    pub cells: usize,
    /// Of which the app writes as Tableau did.
    pub agree: usize,
    /// The first cells that differ.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub differences: Vec<G2Difference>,
    /// Why the field's cells are not checked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_evaluable: Option<String>,
    /// Why the field's cells could not be written (they count as checked and failed).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<String>,
}

/// Where the app's formatter for a hovered field came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum G2MarkSource {
    /// The field's format in the app's query module.
    Module,
    /// The format the sheet's tooltip or label writes the field in, where not its own (the
    /// worksheet's cell format).
    Sheet,
    /// The library's automatic number format, over the field's values in the summary data.
    Automatic,
    /// The library's default for the field's type.
    Default,
}

/// One field of the marks Tableau's rendered view hovered on a worksheet.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct G2MarkField {
    /// The field as the view and the summary data name it.
    pub field: String,
    /// For Measure Values, one entry per member: the member of Measure Names the values belong to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub member: Option<String>,
    /// The query field's key, when the app's query reads the field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    /// Where the app's formatter came from, when the field is checked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<G2MarkSource>,
    /// Distinct values checked.
    pub values: usize,
    /// Of which the app writes as Tableau's view does.
    pub agree: usize,
    /// The first values that differ.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub differences: Vec<G2Difference>,
    /// Distinct values not checked.
    #[serde(default)]
    pub not_evaluable_values: usize,
    /// Why they are not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_evaluable: Option<String>,
}

/// A cell the app writes differently from Tableau.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct G2Difference {
    /// The cell's value, as the capture holds it.
    pub value: serde_json::Value,
    /// Tableau's string.
    pub expected: String,
    /// The app's.
    pub got: String,
    /// For a hovered value: Tableau's text is in the tooltip it showed for the mark (otherwise the
    /// view writes it elsewhere, on a label, or holds it undrawn).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub in_tooltip: bool,
}
