//! Fusion conformance: a fused query must give each of its members exactly the rows the
//! member's own query gives (`docs/spikes/fusion.md`). Checked without Tableau, by projecting
//! the fused result on each member and comparing it with the member's own result under G1's
//! comparison; then the member's G1 is evaluated again from the projection.

use rfm_fabric::dax::DaxValue;
use rfm_ir::gates::{
    ColumnMapping, ColumnRule, G1Report, GateOutcome, IgnoredCandidate, ValueType,
};
use rfm_ir::oracle::Column;
use rfm_ir::plan::{FusedMember, FusedQuery, QueryPlan, ResultSource};
use rfm_validate::gates::g1::{self, G1Options, OracleTable};
use serde::Serialize;

use crate::candidate::{self, result_name};
use crate::run::{QueryTimings, SheetFailure};

/// One fused query of a scenario.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct FusedScore {
    /// The fused query's name (`fused-1`, …).
    pub name: String,
    /// The query's timings, when it ran.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub query: Option<QueryTimings>,
    /// The result's row count.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rows: Option<usize>,
    /// Per chosen member, in the query's member order.
    pub members: Vec<FusedMemberScore>,
    /// Why the query could not run.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// The fused query's failure when it has a class of its own (`queryMemoryLimit`,
    /// `queryTimedOut`); `error` keeps its text. Every member then carries it (`members`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failure: Option<SheetFailure>,
}

impl FusedScore {
    /// A fused query that gave no rows: each chosen member is listed with the query's name
    /// and its failure (or error), and with its own G1, so that no member is left without
    /// a score.
    #[must_use]
    pub fn failed(
        name: &str,
        members: &[(String, Option<GateOutcome>)],
        error: String,
        failure: Option<SheetFailure>,
    ) -> Self {
        let detail = format!(
            "`{name}`: {}",
            failure
                .as_ref()
                .map_or_else(|| error.clone(), SheetFailure::message)
        );
        Self {
            name: name.to_owned(),
            query: None,
            rows: None,
            members: members
                .iter()
                .map(|(name, own_g1)| FusedMemberScore {
                    name: name.clone(),
                    rows: None,
                    conformance: None,
                    g1: None,
                    own_g1: *own_g1,
                    error: Some(detail.clone()),
                })
                .collect(),
            error: Some(error),
            failure,
        }
    }

    /// The query did not fail, and every member whose own query gave a result conforms and
    /// passes G1 from the fused result when it passes from its own.
    #[must_use]
    pub fn passed(&self) -> bool {
        self.error.is_none() && self.members.iter().all(FusedMemberScore::passed)
    }
}

/// One member of a fused query.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct FusedMemberScore {
    /// The worksheet.
    pub name: String,
    /// The member's rows in the fused result.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rows: Option<usize>,
    /// Whether its rows in the fused result are its own query's rows (G1's comparison, with
    /// the own result as the oracle). Absent when the own query gave no result to compare.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub conformance: Option<GateOutcome>,
    /// G1 against Tableau from its rows in the fused result.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub g1: Option<GateOutcome>,
    /// G1 from its own query, for comparison.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub own_g1: Option<GateOutcome>,
    /// Why the member could not be projected or compared.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl FusedMemberScore {
    /// Conforms when compared, and does not lose a G1 pass.
    #[must_use]
    pub fn passed(&self) -> bool {
        self.error.is_none()
            && self.conformance != Some(GateOutcome::Fail)
            && (self.own_g1 != Some(GateOutcome::Pass) || self.g1 == Some(GateOutcome::Pass))
    }
}

/// The member's result taken from the fused result: the rows of its grain, and for each of its
/// own result columns, in order, the fused column that holds it, named as its own query names
/// it.
///
/// # Errors
///
/// When a column the member maps is not in the fused query or its result, or the fused result
/// has no grain column while the member reads one grain.
pub fn project(
    fused: &FusedQuery,
    member: &FusedMember,
    own: &QueryPlan,
    names: &[String],
    rows: &[Vec<DaxValue>],
) -> Result<(Vec<String>, Vec<Vec<DaxValue>>), String> {
    // An empty result carries no columns.
    if rows.is_empty() {
        return Ok((Vec::new(), Vec::new()));
    }
    let index = |name: &str| names.iter().position(|n| n == name);
    let mut columns = Vec::with_capacity(own.result.len());
    let mut out_names = Vec::with_capacity(own.result.len());
    for column in &own.result {
        let mapped = member
            .columns
            .iter()
            .find(|c| c.member == column.name)
            .ok_or_else(|| format!("the member does not map its column `{}`", column.name))?;
        let fused_column = fused
            .query
            .result
            .iter()
            .find(|c| c.name == mapped.fused)
            .ok_or_else(|| format!("the fused query has no column `{}`", mapped.fused))?;
        let name = result_name(fused_column);
        columns.push(index(&name).ok_or_else(|| format!("the fused result has no `{name}`"))?);
        out_names.push(result_name(column));
    }
    let grain = match member.grain {
        None => None,
        Some(g) => {
            let column = fused
                .query
                .result
                .iter()
                .find(|c| c.source == ResultSource::Grain)
                .ok_or("the member reads one grain of a query without a grain column")?;
            let name = result_name(column);
            let at = index(&name).ok_or_else(|| format!("the fused result has no `{name}`"))?;
            let g = i64::try_from(g).map_err(|_| "the grain is out of range".to_owned())?;
            Some((at, g))
        }
    };
    let out_rows = rows
        .iter()
        .filter(|row| {
            grain.is_none_or(|(at, g)| matches!(row.get(at), Some(DaxValue::Int64(v)) if *v == g))
        })
        .map(|row| {
            columns
                .iter()
                .map(|&i| row.get(i).cloned().unwrap_or(DaxValue::Blank))
                .collect()
        })
        .collect();
    Ok((out_names, out_rows))
}

/// Compares a member's rows in the fused result with its own query's rows, with G1's
/// comparison: the own result stands for the oracle, every result column but the grain is a
/// column of it, typed as planned.
///
/// # Errors
///
/// When either result cannot be read as the member's planned columns.
pub fn conformance(
    scenario: &str,
    worksheet: &str,
    own: &QueryPlan,
    own_result: (&[String], &[Vec<DaxValue>]),
    fused_result: (&[String], &[Vec<DaxValue>]),
) -> Result<G1Report, String> {
    let read = |(names, rows): (&[String], &[Vec<DaxValue>])| {
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        candidate::candidate_from(own, &names, rows).map_err(|e| e.to_string())
    };
    let expected = read(own_result)?;
    let actual = read(fused_result)?;
    let kept: Vec<usize> = own
        .result
        .iter()
        .enumerate()
        .filter(|(_, c)| c.source != ResultSource::Grain)
        .map(|(i, _)| i)
        .collect();
    let oracle = OracleTable {
        columns: kept
            .iter()
            .map(|&i| Column {
                field_name: own.result[i].name.clone(),
                field_id: Some(own.result[i].name.clone()),
                data_type: tableau_type(candidate::value_type(own.result[i].value_type)).to_owned(),
            })
            .collect(),
        rows: expected
            .table
            .rows
            .iter()
            .map(|row| kept.iter().map(|&i| row[i].clone()).collect())
            .collect(),
    };
    let mut mapping = ColumnMapping::new(
        kept.iter()
            .map(|&i| ColumnRule::new(own.result[i].name.clone(), own.result[i].name.clone()))
            .collect(),
    );
    // Only the grain is ignored: a value that orders a header is compared like any column.
    let grain = |name: &str| {
        own.result
            .iter()
            .any(|c| c.source == ResultSource::Grain && c.name == name)
    };
    mapping.ignore_candidate = actual
        .mapping
        .ignore_candidate
        .iter()
        .filter(|i| grain(&i.column))
        .cloned()
        .collect();
    if mapping.ignore_candidate.is_empty() {
        mapping.ignore_candidate = own
            .result
            .iter()
            .filter(|c| c.source == ResultSource::Grain)
            .map(|c| IgnoredCandidate {
                column: c.name.clone(),
                reason: "the grain of the row".to_owned(),
            })
            .collect();
    }
    Ok(g1::compare_tables(
        scenario,
        worksheet,
        &oracle,
        &actual.table,
        &mapping,
        &G1Options::default(),
    ))
}

/// Tableau's data type text for a gate type ([`ValueType::from_tableau`] reversed).
const fn tableau_type(value_type: ValueType) -> &'static str {
    match value_type {
        ValueType::Text => "string",
        ValueType::Integer => "int",
        ValueType::Real => "float",
        ValueType::Boolean => "bool",
        ValueType::Date => "date",
        ValueType::DateTime => "date-time",
    }
}

#[cfg(test)]
pub(crate) mod tests {
    #![allow(clippy::unwrap_used, reason = "tests")]

    use rfm_ir::plan::{ColumnRef, FusedColumn, ResultColumn, ScalarType};

    use super::*;

    #[test]
    fn memory_refused_fused_query_lists_every_member() {
        let error = "the DAX query failed (HTTP 400): Resource Governance: This query uses more \
                     memory than the configured limit. Details: consumed memory 1024 MB, \
                     memory limit 1024 MB.";
        let text = "EVALUATE ROW(\"n\", SUM('T'[N]))";
        let members = [
            ("A".into(), Some(GateOutcome::Pass)),
            ("B".into(), Some(GateOutcome::Pass)),
        ];
        let score = FusedScore::failed(
            "fused-1",
            &members,
            error.into(),
            crate::run::SheetFailure::memory_limit(error, text),
        );
        assert!(!score.passed());
        assert_eq!(score.members.len(), 2);
        assert_eq!(score.error.as_deref(), Some(error));
        assert_eq!(
            serde_json::to_value(&score).unwrap()["failure"]["class"],
            "queryMemoryLimit"
        );
        let detail = "`fused-1`: queryMemoryLimit: Fabric refused the query under its memory \
                      limit (1024 MB): 30 bytes, 1 aggregate calls";
        for (member, (name, own_g1)) in score.members.iter().zip(members) {
            assert_eq!(member.name, name);
            assert_eq!(member.own_g1, own_g1);
            assert_eq!(member.error.as_deref(), Some(detail));
        }
    }

    fn column(name: &str, value_type: ScalarType, source: ResultSource) -> ResultColumn {
        ResultColumn {
            name: name.to_owned(),
            instance: format!("inst:{name}").parse().unwrap(),
            oracle_field: format!("[{name}]"),
            value_type,
            source,
        }
    }

    fn group(name: &str) -> ResultColumn {
        let source = ResultSource::GroupBy {
            column: ColumnRef {
                table: "T".to_owned(),
                column: name.to_owned(),
            },
        };
        column(name, ScalarType::String, source)
    }

    fn measure(name: &str) -> ResultColumn {
        let source = ResultSource::Measure {
            name: name.to_owned(),
        };
        column(name, ScalarType::Real, source)
    }

    fn query(result: Vec<ResultColumn>) -> QueryPlan {
        serde_json::from_value(serde_json::json!({
            "table": "T",
            "rowExistence": {"rule": "rows", "column": "@rows"},
            "result": result,
        }))
        .unwrap()
    }

    /// A fused query of two grains: `A` by Area (grain 1) and `B` by Area (grain 2).
    pub(crate) fn fused() -> FusedQuery {
        let q = query(vec![
            group("Area"),
            measure("A"),
            measure("B"),
            column("@grain", ScalarType::Integer, ResultSource::Grain),
        ]);
        let member = |ws: &str, m: &str, grain| FusedMember {
            worksheet: format!("ws:{ws}").parse().unwrap(),
            grain: Some(grain),
            columns: ["Area", m]
                .iter()
                .map(|c| FusedColumn {
                    member: (*c).to_owned(),
                    fused: (*c).to_owned(),
                })
                .collect(),
        };
        FusedQuery {
            name: "fused-1".to_owned(),
            dashboard: "db:Board".parse().unwrap(),
            query: q,
            members: vec![member("One", "A", 1), member("Two", "B", 2)],
            module: None,
        }
    }

    fn s(text: &str) -> DaxValue {
        DaxValue::String(text.to_owned())
    }

    fn names(names: &[&str]) -> Vec<String> {
        names.iter().map(|n| format!("[{n}]")).collect()
    }

    fn fused_rows() -> Vec<Vec<DaxValue>> {
        use DaxValue::{Blank, Double, Int64};
        vec![
            vec![s("North"), Double(1.0), Blank, Int64(1)],
            vec![s("South"), Double(2.0), Blank, Int64(1)],
            vec![s("North"), Blank, Double(5.0), Int64(2)],
        ]
    }

    #[test]
    fn a_member_takes_the_rows_of_its_grain_and_its_columns() {
        let f = fused();
        let own = query(vec![group("Area"), measure("B")]);
        let all = names(&["Area", "A", "B", "@grain"]);
        let (n, rows) = project(&f, &f.members[1], &own, &all, &fused_rows()).unwrap();
        assert_eq!(n, names(&["Area", "B"]));
        assert_eq!(rows, vec![vec![s("North"), DaxValue::Double(5.0)]]);
    }

    #[test]
    fn conformance_passes_on_the_same_rows_and_fails_on_a_row_more() {
        let f = fused();
        let own = query(vec![group("Area"), measure("A")]);
        let all = names(&["Area", "A", "B", "@grain"]);
        let (n, rows) = project(&f, &f.members[0], &own, &all, &fused_rows()).unwrap();
        let mut own_rows = rows.clone();
        own_rows.reverse();
        let pass = conformance("s", "One", &own, (&n, &own_rows), (&n, &rows)).unwrap();
        assert_eq!(pass.outcome, GateOutcome::Pass);
        // A member that read every row of the fused result, not only its grain's.
        let mut wrong = f.members[0].clone();
        wrong.grain = None;
        let (n2, more) = project(&f, &wrong, &own, &all, &fused_rows()).unwrap();
        let fail = conformance("s", "One", &own, (&n, &own_rows), (&n2, &more)).unwrap();
        assert_eq!(fail.outcome, GateOutcome::Fail);
    }
}
