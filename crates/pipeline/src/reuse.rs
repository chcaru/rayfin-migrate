//! The keys of what a run hands on, and the reuse of an earlier run's query results.
//!
//! | Key | Over | Changes when |
//! |---|---|---|
//! | content | the deployed TMDL's key and the derive run the model was refreshed on | the model's definition or its tables change |
//! | data (per scenario) | the content key, the scenario's plan and every planned query's DAX | the plan, the queries or the model's contents change |
//! | query (per worksheet) | the content key, the query plan, its DAX and the number of warm runs | that one query, its timings' definition or the model's contents change |
//!
//! A query whose key is recorded next to its result in the output directory
//! (`queries/<worksheet>.json`) is not sent again: its saved result is read back and G1 is
//! evaluated on it afresh, so that a new capture or a change to the gate is followed without
//! querying. Anything that cannot be read back exactly counts as absent, and the query runs.

use rfm_fabric::dax::{DaxType, DaxValue};
use rfm_ir::plan::{DataPlan, QueryPlan};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::PipelineError;
use crate::freshness::digest;
use crate::run::QueryTimings;

/// The schema version of [`QueryRecord`].
pub(crate) const QUERY_RECORD_VERSION: u32 = 1;

/// The key of the model's contents: its definition and the tables it was refreshed on.
pub(crate) fn content_key(tmdl_key: &str, derive_run: &str) -> String {
    digest(&[b"content", tmdl_key.as_bytes(), derive_run.as_bytes()])
}

/// The key of one scenario's result: the model's contents, the plan, and every planned
/// query's DAX (or why it cannot be emitted), in plan order.
///
/// # Errors
///
/// [`PipelineError::Key`] when the plan cannot be serialized: a key that silently stopped
/// following the plan would let a stale result pass for a current one.
pub(crate) fn data_key(content: &str, plan: &DataPlan) -> Result<String, PipelineError> {
    let plan_json = key_json("the data plan", plan)?;
    let queries: Vec<String> = plan
        .worksheets
        .iter()
        .map(|w| match &w.query {
            Some(query) => rfm_plan::dax::query(query).unwrap_or_else(|e| format!("error: {e}")),
            None => String::new(),
        })
        .collect();
    let mut parts: Vec<&[u8]> = vec![b"data", content.as_bytes(), &plan_json];
    parts.extend(queries.iter().map(String::as_bytes));
    Ok(digest(&parts))
}

/// The key of one query's result.
///
/// # Errors
///
/// [`PipelineError::Key`] when the query plan cannot be serialized.
pub(crate) fn query_key(
    content: &str,
    query: &QueryPlan,
    dax: &str,
    warm_runs: usize,
) -> Result<String, PipelineError> {
    let query_json = key_json("a query plan", query)?;
    Ok(digest(&[
        b"query",
        content.as_bytes(),
        &query_json,
        dax.as_bytes(),
        warm_runs.to_string().as_bytes(),
    ]))
}

fn key_json<T: Serialize + ?Sized>(
    what: &'static str,
    value: &T,
) -> Result<Vec<u8>, PipelineError> {
    serde_json::to_vec(value).map_err(|source| PipelineError::Key { what, source })
}

/// Written next to a query's DAX after its result is saved: the key it ran under and its
/// timings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct QueryRecord {
    pub schema_version: u32,
    pub key: String,
    pub timings: QueryTimings,
}

impl QueryRecord {
    /// Whether the saved result is the result of the query under `key`.
    pub(crate) fn matches(&self, key: &str) -> bool {
        self.schema_version == QUERY_RECORD_VERSION && self.key == key
    }
}

/// A saved result read back: the column names and the rows.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct SavedResult {
    pub names: Vec<String>,
    pub rows: Vec<Vec<DaxValue>>,
}

/// Reads back a result as the run saved it (`results/<worksheet>.json`), typing every value by
/// its column's type. `None` when a column has no single type that tells its values apart
/// (unknown or variant, with values that are not blank) or a value does not fit its type, and
/// when the values read back would not be saved exactly as they are.
pub(crate) fn read_result(saved: &Value) -> Option<SavedResult> {
    let columns = saved.get("columns")?.as_array()?;
    let mut names = Vec::with_capacity(columns.len());
    let mut types = Vec::with_capacity(columns.len());
    for column in columns {
        names.push(column.get("name")?.as_str()?.to_owned());
        types.push(serde_json::from_value::<DaxType>(column.get("dataType")?.clone()).ok()?);
    }
    let saved_rows = saved.get("rows")?.as_array()?;
    let mut rows = Vec::with_capacity(saved_rows.len());
    for row in saved_rows {
        let values = row.as_array()?;
        if values.len() != types.len() {
            return None;
        }
        let row: Vec<DaxValue> = values
            .iter()
            .zip(&types)
            .map(|(value, data_type)| typed(value, *data_type))
            .collect::<Option<_>>()?;
        rows.push(row);
    }
    // The saved form is lossy only where a type would not tell values apart; refuse anything
    // that does not round-trip.
    if serde_json::to_value(&rows).ok()? != Value::Array(saved_rows.clone()) {
        return None;
    }
    Some(SavedResult { names, rows })
}

fn typed(value: &Value, data_type: DaxType) -> Option<DaxValue> {
    if value.is_null() {
        return Some(DaxValue::Blank);
    }
    Some(match (data_type, value) {
        (DaxType::Boolean, Value::Bool(b)) => DaxValue::Boolean(*b),
        (DaxType::Int64, Value::Number(n)) => DaxValue::Int64(n.as_i64()?),
        (DaxType::Double, Value::Number(n)) => DaxValue::Double(n.as_f64()?),
        (DaxType::Double, Value::String(s)) => DaxValue::Double(match s.as_str() {
            "NaN" => f64::NAN,
            "Infinity" => f64::INFINITY,
            "-Infinity" => f64::NEG_INFINITY,
            _ => return None,
        }),
        (DaxType::Decimal, Value::String(s)) => DaxValue::Decimal(s.clone()),
        (DaxType::DateTime, Value::String(s)) => DaxValue::DateTime(s.clone()),
        (DaxType::String, Value::String(s)) => DaxValue::String(s.clone()),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, reason = "tests")]

    use serde_json::json;

    use super::*;

    fn plan() -> DataPlan {
        serde_json::from_value(json!({
            "workbook": "wb:w",
            "designs": [],
            "worksheets": []
        }))
        .unwrap()
    }

    #[test]
    fn the_data_key_follows_the_plan_and_the_contents_and_nothing_else() {
        let a = content_key("tmdl", "run1");
        assert_eq!(a, content_key("tmdl", "run1"));
        assert_ne!(a, content_key("tmdl2", "run1"));
        assert_ne!(a, content_key("tmdl", "run2"));
        // Length prefixes keep the parts apart.
        assert_ne!(content_key("ab", "c"), content_key("a", "bc"));

        let base = plan();
        let key = data_key(&a, &base).unwrap();
        assert_eq!(key, data_key(&a, &plan()).unwrap());
        assert_ne!(key, data_key(&content_key("tmdl", "run2"), &base).unwrap());
        let mut other = base;
        other.workbook = rfm_ir::NodeId::parse("wb:w2").unwrap();
        assert_ne!(key, data_key(&a, &other).unwrap());
    }

    #[test]
    fn a_value_that_cannot_be_serialized_fails_its_key() {
        // A map with non-string keys is one thing serde_json refuses; the key must not fall back
        // to the bytes of nothing.
        let mut map = std::collections::BTreeMap::new();
        map.insert((1, 2), 3);
        let error = key_json("a test value", &map).unwrap_err();
        assert!(matches!(
            error,
            PipelineError::Key {
                what: "a test value",
                ..
            }
        ));
        assert!(key_json("a test value", &[1, 2]).is_ok());
    }

    #[test]
    fn a_saved_result_reads_back_exactly() {
        let saved = json!({
            "columns": [
                {"name": "[a]", "dataType": "int64", "declared": true},
                {"name": "[b]", "dataType": "double", "declared": true},
                {"name": "[c]", "dataType": "string", "declared": true},
                {"name": "[d]", "dataType": "dateTime", "declared": true},
                {"name": "[e]", "dataType": "decimal", "declared": true},
                {"name": "[f]", "dataType": "boolean", "declared": true}
            ],
            "rows": [
                [1, 0.1, "NaN", "2024-01-02T00:00:00", "1.2500", true],
                [null, "NaN", "", null, null, false],
                [-9_007_199_254_740_993_i64, "-Infinity", "x", "2024-01-02T03:04:05.006", "-3", null]
            ],
            "atRowLimit": false
        });
        let result = read_result(&saved).unwrap();
        assert_eq!(result.names, ["[a]", "[b]", "[c]", "[d]", "[e]", "[f]"]);
        assert_eq!(
            result.rows.first().unwrap()[2],
            DaxValue::String("NaN".into())
        );
        assert!(matches!(result.rows[1][1], DaxValue::Double(x) if x.is_nan()));
        assert_eq!(result.rows[2][0], DaxValue::Int64(-9_007_199_254_740_993));
        assert_eq!(result.rows[0][4], DaxValue::Decimal("1.2500".into()));
    }

    #[test]
    fn a_saved_result_that_does_not_round_trip_is_not_reused() {
        let column = |t: &str| json!([{"name": "[a]", "dataType": t, "declared": true}]);
        for (data_type, value) in [
            ("int64", json!(1.5)),
            ("double", json!("1.5")),
            ("string", json!(1)),
            ("variant", json!("x")),
            ("unknown", json!(1)),
        ] {
            let saved = json!({"columns": column(data_type), "rows": [[value]]});
            assert_eq!(read_result(&saved), None, "{data_type} {value}");
        }
        // An integer saved in a double column would come back as `1.0`.
        let saved = json!({"columns": column("double"), "rows": [[1]]});
        assert_eq!(read_result(&saved), None);
        // A row of the wrong width.
        let saved = json!({"columns": column("string"), "rows": [["a", "b"]]});
        assert_eq!(read_result(&saved), None);
        // Blank-only unknown columns and empty results read back.
        let saved = json!({"columns": column("unknown"), "rows": [[null]]});
        assert!(read_result(&saved).is_some());
        let saved = json!({"columns": [], "rows": []});
        assert_eq!(
            read_result(&saved),
            Some(SavedResult {
                names: vec![],
                rows: vec![]
            })
        );
    }

    #[test]
    fn a_record_matches_only_its_key_and_version() {
        let record = QueryRecord {
            schema_version: QUERY_RECORD_VERSION,
            key: "k".into(),
            timings: QueryTimings::from_runs(&[1, 2], &[]),
        };
        assert!(record.matches("k"));
        assert!(!record.matches("k2"));
        let old = QueryRecord {
            schema_version: 0,
            ..record
        };
        assert!(!old.matches("k"));
    }
}
