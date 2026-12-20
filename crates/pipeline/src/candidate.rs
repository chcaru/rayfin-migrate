//! From a planned query and its DAX result to the candidate table gate G1 compares.

use rfm_fabric::dax::{DaxQuery, DaxResult, DaxType, DaxValue};
use rfm_ir::NodeId;
use rfm_ir::gates::{
    CandidateColumn, CandidateTable, Cell, ColumnMapping, ColumnRule, G1Report, IgnoredCandidate,
    ValueType, temporal,
};
use rfm_ir::oracle::{EvidenceCapture, OracleCapture};
use rfm_ir::plan::{DataPlan, QueryPlan, QueryVariant, ResultColumn, ResultSource, ScalarType};
use rfm_plan::Deviation;
use rfm_plan::template::State;
use rfm_validate::gates::g1::Candidate;
use rfm_validate::gates::g1::geo::GeoReport;
use rfm_validate::gates::g3::Judged;

/// Why a DAX result cannot be compared.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum CandidateError {
    /// The query cannot be emitted.
    #[error("cannot emit the query: {0}")]
    Emit(String),
    /// A planned result column is not in the result.
    #[error("the result has no column `{0}`")]
    MissingColumn(String),
    /// The result has a column the plan does not have.
    #[error("the result has an unplanned column `{0}`")]
    UnexpectedColumn(String),

    /// A value cannot be read as its column's type.
    #[error("column `{column}`, row {row}: {message}")]
    Value {
        /// The result column.
        column: String,
        /// The row, from 0.
        row: usize,
        /// What is wrong.
        message: String,
    },
}

/// The DAX type the service reports for a planned type.
#[must_use]
pub const fn dax_type(value_type: ScalarType) -> DaxType {
    match value_type {
        ScalarType::Boolean => DaxType::Boolean,
        ScalarType::Integer => DaxType::Int64,
        ScalarType::Real => DaxType::Double,
        ScalarType::String => DaxType::String,
        ScalarType::Date | ScalarType::DateTime => DaxType::DateTime,
    }
}

/// The gate's type of a planned type.
#[must_use]
pub const fn value_type(value_type: ScalarType) -> ValueType {
    match value_type {
        ScalarType::Boolean => ValueType::Boolean,
        ScalarType::Integer => ValueType::Integer,
        ScalarType::Real => ValueType::Real,
        ScalarType::String => ValueType::Text,
        ScalarType::Date => ValueType::Date,
        ScalarType::DateTime => ValueType::DateTime,
    }
}

pub use rfm_plan::dax::result_name;

/// The DAX query of a plan, with the type of every result column declared, so that a column
/// whose values are all blank still has its type and a value of another type is an error. The
/// deviation, when the run plans one, is passed to the emitter for the rules it realizes.
///
/// # Errors
///
/// [`CandidateError::Emit`] when the plan cannot be emitted.
pub fn dax_query(
    query: &QueryPlan,
    deviation: Option<Deviation>,
) -> Result<DaxQuery, CandidateError> {
    let text = rfm_plan::dax::query_with(query, deviation)
        .map_err(|e| CandidateError::Emit(e.to_string()))?;
    Ok(dax_query_text(query, text))
}

/// `text`, a query whose result columns are the plan's, with the type of every result column
/// declared as [`dax_query`] does: for a query rendered from a module.
#[must_use]
pub fn dax_query_text(query: &QueryPlan, text: String) -> DaxQuery {
    query.result.iter().fold(DaxQuery::new(text), |q, column| {
        q.expect(result_name(column), dax_type(column.value_type))
    })
}

/// The candidate table of a DAX result and its mapping to the oracle: one candidate column per
/// planned result column, named as the plan names it and typed from the plan, mapped to the
/// oracle field of the column instance it stands for. No hand-written mapping is involved.
///
/// # Errors
///
/// [`CandidateError`] when a planned column is missing, an unplanned one is present, or a value
/// cannot be read as its column's type.
pub fn candidate(query: &QueryPlan, result: &DaxResult) -> Result<Candidate, CandidateError> {
    let names: Vec<&str> = result.columns.iter().map(|c| c.name.as_str()).collect();
    candidate_from(query, &names, &result.rows)
}

/// Gate G1 on the result of a planned query (its column names and rows): the one judge of a
/// generated query's rows against Tableau's, which the data run and gate G3's live mode
/// ([`values_judge`]) both use.
///
/// # Errors
///
/// [`CandidateError`] when the result cannot be read as the plan's candidate table.
pub fn judge(
    capture: &OracleCapture,
    scenario: &str,
    worksheet: &str,
    query: &QueryPlan,
    names: &[&str],
    rows: &[Vec<DaxValue>],
) -> Result<G1Report, CandidateError> {
    Ok(judge_geo((capture, None), scenario, worksheet, query, names, rows)?.0)
}

/// [`judge`], with the geographic rule's own report when the query places marks at generated
/// coordinates ([`crate::geo::evaluate`]), and with the evidence whose hovers decide the
/// layer-null rule when there is one.
///
/// # Errors
///
/// [`CandidateError`] when the result cannot be read as the plan's candidate table.
pub fn judge_geo(
    capture: (&OracleCapture, Option<&EvidenceCapture>),
    scenario: &str,
    worksheet: &str,
    query: &QueryPlan,
    names: &[&str],
    rows: &[Vec<DaxValue>],
) -> Result<(G1Report, Option<GeoReport>), CandidateError> {
    let candidate = candidate_from(query, names, rows)?;
    Ok(crate::geo::evaluate(
        capture, scenario, worksheet, query, candidate,
    ))
}

/// Gate G3's values judge in live mode (`rfm_validate::gates::g3::ValuesJudge`): for a
/// `(scenario, worksheet, text)` the app drew, [`judge`] on the result `result(text)` the
/// endpoint returned for it, the worksheet's saved query plan taking the result columns of the
/// variant of its module that serves the scenario's state (`states`, by scenario id). Anything
/// that keeps G1 from running (no module, an unknown state, no served variant, a text the
/// endpoint did not run or refused, a result that is not the plan's) makes the values not
/// evaluable, with the reason.
pub fn values_judge<'a, R>(
    plan: &'a DataPlan,
    states: &'a [(String, Result<State, String>)],
    capture: &'a OracleCapture,
    result: R,
) -> impl Fn(&str, &str, &str) -> Judged + Sync + 'a
where
    R: Fn(&str) -> Option<Result<DaxResult, String>> + Sync + 'a,
{
    move |scenario, worksheet, text| {
        let judged = || -> Result<Judged, String> {
            let w = plan
                .worksheets
                .iter()
                .find(|w| w.name == worksheet)
                .ok_or("the data plan has no such worksheet")?;
            let (Some(query), Some(module)) = (&w.query, &w.module) else {
                return Err("the data plan has no query module for the worksheet".to_owned());
            };
            let state = states
                .iter()
                .find(|(s, _)| s == scenario)
                .and_then(|(_, s)| s.as_ref().ok())
                .ok_or("the scenario's state is not known")?;
            let Some(QueryVariant::Served {
                result: columns, ..
            }) = rfm_plan::template::select(module, state)
            else {
                return Err("no served variant applies to the state".to_owned());
            };
            let mut query = query.clone();
            query.result.clone_from(columns);
            let dax = result(text).ok_or("the endpoint did not run the text")??;
            let names: Vec<&str> = dax.columns.iter().map(|c| c.name.as_str()).collect();
            let report = judge(capture, scenario, worksheet, &query, &names, &dax.rows)
                .map_err(|e| e.to_string())?;
            Ok(Judged::of(&report))
        };
        judged().unwrap_or_else(|reason| Judged::not_evaluable(&reason))
    }
}

pub(crate) fn candidate_from(
    query: &QueryPlan,
    names: &[&str],
    result_rows: &[Vec<DaxValue>],
) -> Result<Candidate, CandidateError> {
    let order: Vec<&NodeId> = query.order_values.iter().map(|o| &o.instance).collect();
    candidate_ignoring(&query.result, &order, names, result_rows)
}

/// The candidate table of a DAX result whose columns are `result` (each named [`result_name`]),
/// as [`candidate`] builds it for a planned query: for a query written by hand, whose result
/// columns are read from the app's query module instead of a plan.
///
/// # Errors
///
/// As [`candidate`].
pub fn candidate_of(
    result: &[ResultColumn],
    names: &[&str],
    result_rows: &[Vec<DaxValue>],
) -> Result<Candidate, CandidateError> {
    candidate_ignoring(result, &[], names, result_rows)
}

/// [`candidate_of`], with the columns of the instances `order` (the values that order a
/// header's members, [`rfm_ir::plan::OrderValue`]) ignored as the grain is.
fn candidate_ignoring(
    result: &[ResultColumn],
    order: &[&NodeId],
    names: &[&str],
    result_rows: &[Vec<DaxValue>],
) -> Result<Candidate, CandidateError> {
    for name in names {
        if !result.iter().any(|r| result_name(r) == *name) {
            return Err(CandidateError::UnexpectedColumn((*name).to_owned()));
        }
    }
    // An empty result carries no columns; its rows are trivially empty.
    let indexes: Vec<Option<usize>> = result
        .iter()
        .map(|r| {
            let index = names.iter().position(|n| *n == result_name(r));
            match (index, result_rows.is_empty()) {
                (Some(i), _) => Ok(Some(i)),
                (None, true) => Ok(None),
                (None, false) => Err(CandidateError::MissingColumn(r.name.clone())),
            }
        })
        .collect::<Result<_, _>>()?;
    let mut rows = Vec::with_capacity(result_rows.len());
    for (row_index, row) in result_rows.iter().enumerate() {
        let mut cells = Vec::with_capacity(result.len());
        for (column, index) in result.iter().zip(&indexes) {
            let value = index.and_then(|i| row.get(i)).unwrap_or(&DaxValue::Blank);
            cells.push(cell(value, column.value_type).map_err(|message| {
                CandidateError::Value {
                    column: column.name.clone(),
                    row: row_index,
                    message,
                }
            })?);
        }
        rows.push(cells);
    }
    let table = CandidateTable {
        columns: result
            .iter()
            .map(|r| CandidateColumn::typed(r.name.clone(), value_type(r.value_type)))
            .collect(),
        rows,
    };
    // The grain column tells apart the rows of a query with grains; it is not a Tableau column.
    let (grain, rest): (Vec<_>, Vec<_>) =
        result.iter().partition(|r| r.source == ResultSource::Grain);
    // A value that orders a header's members is read by the app to order it, never drawn.
    let (ordering, columns): (Vec<_>, Vec<_>) =
        rest.into_iter().partition(|r| order.contains(&&r.instance));
    let mut mapping = ColumnMapping::new(
        columns
            .iter()
            .map(|r| {
                let mut rule = ColumnRule::new(r.oracle_field.clone(), r.name.clone());
                if matches!(
                    r.source,
                    ResultSource::Parameter {
                        reference_line_only: true,
                        ..
                    }
                ) {
                    rule.when_absent = Some(
                        "a parameter the view reads only as a reference line's value, which \
                         Tableau's summary data carries in some views and not in others"
                            .to_owned(),
                    );
                }
                rule
            })
            .collect(),
    );
    mapping.ignore_candidate = grain
        .iter()
        .map(|r| IgnoredCandidate {
            column: r.name.clone(),
            reason: "the grain of the row, which the query adds to tell its grains apart; \
                     Tableau's summary data has no such column"
                .to_owned(),
        })
        .chain(ordering.iter().map(|r| {
            IgnoredCandidate {
                column: r.name.clone(),
                reason: "the value that orders a header's members, which the app reads to order \
                     it; Tableau's summary data has no such column"
                    .to_owned(),
            }
        }))
        .collect();
    Ok(Candidate { table, mapping })
}

fn cell(value: &DaxValue, value_type: ScalarType) -> Result<Cell, String> {
    Ok(match value {
        DaxValue::Blank => Cell::Null,
        DaxValue::Boolean(b) => Cell::Boolean(*b),
        DaxValue::Int64(i) if value_type == ScalarType::Real =>
        {
            #[allow(clippy::cast_precision_loss, reason = "a real column holds doubles")]
            Cell::real(*i as f64)
        }
        DaxValue::Int64(i) => Cell::Integer(*i),
        DaxValue::Double(d) => Cell::real(*d),
        DaxValue::Decimal(text) => Cell::real(
            text.parse::<f64>()
                .map_err(|_| format!("`{text}` is not a number"))?,
        ),
        DaxValue::String(text) => Cell::text(text.clone()),
        DaxValue::DateTime(text) => {
            let parts = temporal::parse_date_time(text)
                .ok_or_else(|| format!("`{text}` is not a date-time"))?;
            if value_type == ScalarType::Date {
                if !parts.is_midnight() {
                    return Err(format!("the date `{text}` has a time of day"));
                }
                Cell::date(temporal::format_date(parts.days))
            } else {
                Cell::date_time(temporal::format_date_time(parts.millis()))
            }
        }
        // `DaxValue` is non-exhaustive.
        #[allow(unreachable_patterns, reason = "future variants")]
        other => return Err(format!("unsupported value {other:?}")),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rfm_ir::plan::{ColumnRef, ExistenceRule, ResultColumn, ResultSource, RowExistence};

    fn plan() -> QueryPlan {
        let column = |name: &str, field: &str, value_type| ResultColumn {
            name: name.to_owned(),
            instance: rfm_ir::NodeId::parse("ci:x").unwrap(),
            oracle_field: field.to_owned(),
            value_type,
            source: ResultSource::Measure {
                name: name.to_owned(),
            },
        };
        QueryPlan {
            table: "T".to_owned(),
            group_by: vec![ColumnRef {
                table: "T".to_owned(),
                column: "D".to_owned(),
            }],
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
            result: vec![
                column("D", "[ds].[none:D:nk]", ScalarType::Date),
                column("M", "[ds].[sum:M:qk]", ScalarType::Real),
            ],
            sets: Vec::new(),
            text_ranks: Vec::new(),
            manual_ranks: Vec::new(),
            undecided_extremes: Vec::new(),
            order_values: Vec::new(),
        }
    }

    const NAMES: [&str; 2] = ["[D]", "[M]"];
    #[test]
    fn results_convert_by_the_planned_types() {
        let rows = vec![
            vec![
                DaxValue::DateTime("2021-01-01T00:00:00".to_owned()),
                DaxValue::Int64(3),
            ],
            vec![DaxValue::Blank, DaxValue::Blank],
        ];
        let c = candidate_from(&plan(), &NAMES, &rows).unwrap();
        assert_eq!(
            c.table.rows,
            vec![
                vec![Cell::date("2021-01-01"), Cell::real(3.0)],
                vec![Cell::Null, Cell::Null]
            ]
        );
        assert_eq!(c.mapping.columns[1].oracle, "[ds].[sum:M:qk]");
        assert_eq!(c.mapping.columns[1].candidate.as_deref(), Some("M"));
    }

    #[test]
    fn unplanned_missing_and_mistyped_values_are_errors() {
        let blank = vec![vec![DaxValue::Blank, DaxValue::Blank, DaxValue::Blank]];
        let extra = candidate_from(&plan(), &["[D]", "[M]", "[X]"], &blank);
        assert!(matches!(extra, Err(CandidateError::UnexpectedColumn(_))));
        let missing = candidate_from(&plan(), &["[D]"], &[vec![DaxValue::Blank]]);
        assert!(matches!(missing, Err(CandidateError::MissingColumn(_))));
        let timed = vec![vec![
            DaxValue::DateTime("2021-01-01T10:00:00".to_owned()),
            DaxValue::Blank,
        ]];
        let mistyped = candidate_from(&plan(), &NAMES, &timed);
        assert!(matches!(mistyped, Err(CandidateError::Value { .. })));
    }

    #[test]
    fn an_empty_result_has_the_planned_columns() {
        let c = candidate_from(&plan(), &[], &[]).unwrap();
        assert_eq!(c.table.columns.len(), 2);
        assert!(c.table.rows.is_empty());
    }

    #[test]
    fn a_value_that_orders_a_header_is_ignored_and_never_mapped() {
        let mut query = plan();
        let instance = rfm_ir::NodeId::parse("ci:order").unwrap();
        query.result.push(ResultColumn {
            name: "M (order)".to_owned(),
            instance: instance.clone(),
            oracle_field: String::new(),
            value_type: ScalarType::Real,
            source: ResultSource::Measure {
                name: "M (order)".to_owned(),
            },
        });
        query.order_values.push(rfm_ir::plan::OrderValue {
            instance,
            header: rfm_ir::NodeId::parse("ci:x").unwrap(),
            using: rfm_ir::NodeId::parse("ci:x").unwrap(),
            enclosing: Vec::new(),
        });
        let c = candidate_from(&query, &[], &[]).unwrap();
        assert_eq!(c.table.columns.len(), 3);
        assert_eq!(c.mapping.columns.len(), 2);
        let ignored: Vec<&str> = c
            .mapping
            .ignore_candidate
            .iter()
            .map(|i| i.column.as_str())
            .collect();
        assert_eq!(ignored, ["M (order)"]);
    }

    #[test]
    fn only_a_reference_line_parameter_may_be_absent_from_the_summary_data() {
        let mut query = plan();
        for (name, reference_line_only) in [("Line", true), ("Shelf", false)] {
            query.result.push(ResultColumn {
                name: name.to_owned(),
                instance: rfm_ir::NodeId::parse("ci:p").unwrap(),
                oracle_field: format!("[Parameters].[{name}]"),
                value_type: ScalarType::Real,
                source: ResultSource::Parameter {
                    parameter: rfm_ir::NodeId::parse("ci:p").unwrap(),
                    value: rfm_ir::plan::Literal::Integer { value: 2 },
                    reference_line_only,
                },
            });
        }
        let c = candidate_from(&query, &[], &[]).unwrap();
        let absent: Vec<bool> = c
            .mapping
            .columns
            .iter()
            .map(|r| r.when_absent.is_some())
            .collect();
        assert_eq!(absent, vec![false, false, true, false]);
    }
}
