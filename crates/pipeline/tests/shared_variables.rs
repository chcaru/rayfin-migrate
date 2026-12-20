#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::print_stderr,
    reason = "a live test reports progress and may panic"
)]
//! Where the service evaluates a variable of a measure's body, which decides what the emitter
//! may write once as a variable (`VAR __sv<n>`, `bind_shared` in `crates/plan/src/dax.rs`). The
//! emitter moves a subexpression the body reads more than once to the head of the body; where
//! the text written in full read it only under a condition (an `IF` or a `SWITCH` branch), the
//! variable stands outside the condition, which keeps the meaning only if the engine evaluates
//! the variable where it is read.
//!
//! **It does not, in every position.** Each case below is a query of the emitter's shape over
//! the cross-engine model (`Cases`, written by `tests/cross_engine.rs`; this test only reads
//! it), with the variable at the head of a measure body or of a query level-of-detail body
//! inside `CALCULATE`, read in an `IF` branch or a `SWITCH` branch, at the grain of a row or of
//! a group of rows. In the `raises` cases the variable holds a conversion that raises for the
//! rows the condition excludes (`DATE` of a year out of range, `MID` from a start before the
//! first character). Each case runs:
//!
//! - **full**: the body with the subexpression written at each read. It never raises: a branch
//!   the condition does not take is not evaluated.
//! - **shared**: the variable at the head, read only under the condition. In the `raises` cases
//!   it raises in four of the six positions (the error points at the variable), so the engine
//!   evaluated the variable eagerly; which positions raise is in the record.
//! - **counter** (`raises` cases): the shared text with one read outside the condition. It must
//!   raise, which shows that the conversion raises for rows of the result.
//!
//! In the `safe` cases the variable holds only what cannot raise (what the emitter still
//! binds): shared and full must return the same rows. The emitter's rule follows: only a
//! subexpression that cannot raise is bound (`CANNOT_RAISE` in `dax.rs`).
//!
//! The `makedate` case is a form the emitter writes with a variable of its own that can raise:
//! `MAKEDATE`'s `VAR` holding an `EDATE`, which stands inside the branch its bounds guard. Its
//! full text is the emitter's, exactly; it must not raise, while the same variable moved to the
//! head of the body (shared) and the counter-case do.
//!
//! Every outcome (rows, or that the text raised) is compared with the record in
//! `crates/plan/tests/fixtures/shared_variables_expected.json`; `RFM_SHARED_RECORD=1` rewrites
//! it.
//!
//! ```text
//! cargo test -p rfm-pipeline --test shared_variables -- --ignored --nocapture
//! ```
//!
//! Needs the signed-in Azure CLI (or the `RFM_*` token variables), a workspace
//! (`RFM_FABRIC_WORKSPACE_ID`, or `workspaceId` in `~/.rayfin-migrate/dev-environment.json`) and
//! the model `rfm_slice_model_pe_xengine` that the cross-engine test deploys. Output goes to
//! `~/.rayfin-migrate/out/pe/shared/`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use rfm_fabric::dax::{DaxQuery, DaxResult, DaxTransport, DaxValue, ExecuteQueriesTransport};
use rfm_fabric::{
    AzureCliTokenProvider, EnvTokenProvider, FabricClient, HttpClient, PowerBiClient, TokenProvider,
};
use serde_json::{Value, json};

const MODEL: &str = "rfm_slice_model_pe_xengine";

/// `DATE` of a year out of range raises: the year is 1,000 times `N`, which is in range for an
/// `N` of 0 to 9 and out of it for the rows' -7, -1, 10 and 2147483647.
const DATE_VALUE: &str = "DATE(MIN('Cases'[N]) * 1000, 1, 1)";
const DATE_GUARD: &str = "MIN('Cases'[N]) >= 0 && MIN('Cases'[N]) <= 9";

/// `MID` from a start before the first character raises: the rows' `N` of 0, -1 and -7. Row 12
/// is excluded for another reason: its third character is the high half of a surrogate pair,
/// which `MID` cuts, and the service then fails the whole query without a message.
const MID_VALUE: &str = "MID(MIN('Cases'[S]), MIN('Cases'[N]), 2)";
const MID_GUARD: &str = "MIN('Cases'[N]) >= 1 && MIN('Cases'[Id]) <> 12";

/// What the emitter still binds: an aggregate under a constant date's filter, and a division,
/// neither of which can raise. The guard is the same as `DATE_GUARD`'s.
const SAFE_VALUE: &str = "DIVIDE(CALCULATE(SUM('Cases'[X]), KEEPFILTERS(TREATAS({DATE(2001, 1, 1)}, \
                          'Cases'[D]))) + SUM('Cases'[Y]), MIN('Cases'[N]))";

/// `MAKEDATE([N] + 2000, 2, 29)` as the emitter writes it (the `makedate_leap` case of
/// `tests/snapshots/cross_engine__cross_engine.snap`): its own variable `__r3` holds an `EDATE`
/// that raises for the row whose `N` is 2147483647, and stands inside the branch the bounds
/// guard, not at the head of the body.
const MAKEDATE_ARGS: &str = "VAR __a4 = (VAR __l1 = MIN('Cases'[N]) VAR __r2 = 2000 RETURN \
                             IF(ISBLANK(__l1) || ISBLANK(__r2), BLANK(), __l1 + __r2)) VAR __a5 = \
                             2 VAR __a6 = 29";
const MAKEDATE_GUARD: &str = "ABS(__a5) <= 120000 && ABS(__a6) <= 3660000 && __a4 >= 1900 && \
                              __a4 <= 9999 && (__a4 - 1900) * 12 + __a5 >= 1 && (__a4 - 1900) * \
                              12 + __a5 <= 97200";
const MAKEDATE_VALUE: &str = "EDATE(DATE(1900, 1, 1), (__a4 - 1900) * 12 + __a5 - 1) + __a6 - 1";
const MAKEDATE_RANGE: &str = "IF(__r3 >= DATE(1900, 1, 1) && __r3 <= DATE(9999, 12, 31), __r3)";

/// The emitter's `MAKEDATE` (full: its variable inside the guarded branch), the same with the
/// variable at the head of the body (shared), and that with a read outside the guard (counter).
fn make_date() -> [String; 3] {
    [
        format!(
            "({MAKEDATE_ARGS} VAR __r3 = {MAKEDATE_VALUE} RETURN IF(ISBLANK(__a4), BLANK(), \
             IF({MAKEDATE_GUARD}, {MAKEDATE_RANGE})))"
        ),
        format!(
            "({MAKEDATE_ARGS} RETURN IF(ISBLANK(__a4), BLANK(), IF({MAKEDATE_GUARD}, VAR __r3 = \
             {MAKEDATE_VALUE} RETURN {MAKEDATE_RANGE})))"
        ),
        format!(
            "({MAKEDATE_ARGS} VAR __r3 = {MAKEDATE_VALUE} RETURN IF(ISBLANK(__a4), BLANK(), \
             __r3))"
        ),
    ]
}

struct Case {
    key: &'static str,
    /// The columns the query groups by.
    grain: &'static [&'static str],
    /// Whether the variable raises for rows the condition excludes.
    raises: bool,
    shared: String,
    full: String,
    counter: String,
}

/// A body whose variable is read twice, only in `IF`'s true branch.
fn in_if(value: &str, guard: &str) -> [String; 3] {
    let reads = |v: &str| format!("YEAR({v}) + MONTH({v})");
    let reads = |v: &str| {
        if value.starts_with("DATE(") {
            reads(v)
        } else {
            format!("{v} * 2 + {v}")
        }
    };
    [
        format!(
            "(VAR __sv1 = {value} RETURN IF(({guard}), {}))",
            reads("__sv1")
        ),
        format!("IF(({guard}), {})", reads(value)),
        format!(
            "(VAR __sv1 = {value} RETURN IF(({guard}), {}, {}))",
            reads("__sv1"),
            reads("__sv1")
        ),
    ]
}

/// A body whose variable is read twice, only in the first branch of a `SWITCH`.
fn in_switch(value: &str, guard: &str) -> [String; 3] {
    let reads = |v: &str| format!("{v} & \"|\" & {v}");
    let tail = "ISBLANK(MIN('Cases'[N])), \"null\"";
    [
        format!(
            "(VAR __sv1 = {value} RETURN SWITCH(TRUE(), ({guard}), {}, {tail}, \"excluded\"))",
            reads("__sv1")
        ),
        format!(
            "SWITCH(TRUE(), ({guard}), {}, {tail}, \"excluded\")",
            reads(value)
        ),
        format!(
            "(VAR __sv1 = {value} RETURN SWITCH(TRUE(), ({guard}), {}, {tail}, __sv1 & \"\"))",
            reads("__sv1")
        ),
    ]
}

/// The query level-of-detail form: the body inside `CALCULATE`, its variables at the head of
/// the body so that they see the filters `CALCULATE` sets (here, the row's filter removed, so
/// the body is evaluated over the row's group).
fn in_lod([shared, full, counter]: [String; 3]) -> [String; 3] {
    let lod = |body: &str| {
        format!(
            "CALCULATE(\n            {body},\n            REMOVEFILTERS('Cases'[Id])\n        )"
        )
    };
    [lod(&shared), lod(&full), lod(&counter)]
}

fn cases() -> Vec<Case> {
    let case = |key, grain, raises, [shared, full, counter]: [String; 3]| Case {
        key,
        grain,
        raises,
        shared,
        full,
        counter,
    };
    let (date, mid, safe) = (
        || in_if(DATE_VALUE, DATE_GUARD),
        || in_switch(MID_VALUE, MID_GUARD),
        || in_if(SAFE_VALUE, DATE_GUARD),
    );
    vec![
        case("body-if-row", &["Id"], true, date()),
        case("body-if-group", &["G"], true, date()),
        case("body-switch-row", &["Id"], true, mid()),
        case("body-switch-group", &["G"], true, mid()),
        case("lod-if-row", &["G", "Id"], true, in_lod(date())),
        case("lod-switch-row", &["G", "Id"], true, in_lod(mid())),
        case("safe-body-if-row", &["Id"], false, safe()),
        case(
            "safe-body-switch-group",
            &["G"],
            false,
            in_switch(SAFE_VALUE, DATE_GUARD),
        ),
        case("safe-lod-if-row", &["G", "Id"], false, in_lod(safe())),
        case("makedate-branch-row", &["Id"], true, make_date()),
    ]
}

/// The emitter's query shape: query-scoped measures, `SUMMARIZECOLUMNS` with a row count so
/// that a blank measure keeps its row, and the result's columns by caption.
fn query(case: &Case, body: &str) -> String {
    let columns: Vec<String> = case.grain.iter().map(|c| format!("'Cases'[{c}]")).collect();
    let captions: Vec<String> = case
        .grain
        .iter()
        .map(|c| format!("        \"{c}\", 'Cases'[{c}],\n"))
        .collect();
    format!(
        "DEFINE\n    MEASURE 'Cases'[probe] =\n        {body}\n    VAR __result =\n        \
         SUMMARIZECOLUMNS(\n            {},\n            \"@rows\", COUNTROWS('Cases'),\n            \
         \"@m1\", [probe]\n        )\nEVALUATE\n    SELECTCOLUMNS(\n        __result,\n{}        \
         \"probe\", [@m1]\n    )\n",
        columns.join(",\n            "),
        captions.concat()
    )
}

fn home() -> PathBuf {
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .expect("a home directory")
}

fn workspace_id() -> String {
    if let Some(id) = std::env::var("RFM_FABRIC_WORKSPACE_ID")
        .ok()
        .filter(|v| !v.trim().is_empty())
    {
        return id;
    }
    let path = home().join(".rayfin-migrate").join("dev-environment.json");
    let text =
        std::fs::read_to_string(&path).expect("RFM_FABRIC_WORKSPACE_ID or the dev environment");
    let json: Value = serde_json::from_str(&text).expect("the dev environment is JSON");
    json["workspaceId"]
        .as_str()
        .expect("the dev environment has a workspaceId")
        .to_owned()
}

fn record_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../plan/tests/fixtures/shared_variables_expected.json")
}

fn cell(value: &DaxValue) -> Value {
    match value {
        DaxValue::Decimal(text) => Value::String(text.clone()),
        other => serde_json::to_value(other).expect("a DAX value serializes"),
    }
}

/// The result's rows, each a map of caption to value, sorted.
fn rows(result: &DaxResult) -> Vec<Value> {
    let mut rows: Vec<Value> = result
        .rows
        .iter()
        .map(|row| {
            let map: serde_json::Map<String, Value> = result
                .columns
                .iter()
                .zip(row)
                .map(|(c, v)| {
                    let name = c.name.trim_start_matches('[').trim_end_matches(']');
                    (name.to_owned(), cell(v))
                })
                .collect();
            Value::Object(map)
        })
        .collect();
    rows.sort_by_key(ToString::to_string);
    rows
}

/// What the record holds of an outcome: the rows, or that the text raised (the message is in
/// the observed file, not the record, because the service may reword it).
fn outcome(entry: &Value) -> Value {
    entry
        .get("rows")
        .cloned()
        .unwrap_or_else(|| json!("raises"))
}

#[test]
fn the_makedate_case_is_the_emitters_text() {
    let snapshot = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../plan/tests/snapshots/cross_engine__cross_engine.snap");
    let snapshot = std::fs::read_to_string(snapshot).expect("the cross-engine snapshot");
    let [_, full, _] = make_date();
    assert!(snapshot.contains(&full), "{full}");
}

#[test]
#[ignore = "needs a Fabric workspace, a token and the cross-engine model; only reads"]
fn a_variable_is_evaluated_at_the_head_of_its_body() {
    let ws = workspace_id();
    let env = EnvTokenProvider::new();
    let tokens: Arc<dyn TokenProvider> = if env.is_configured() {
        Arc::new(env)
    } else {
        Arc::new(AzureCliTokenProvider::new().expect("the Azure CLI is needed for tokens"))
    };
    let http = HttpClient::new(tokens);
    let fabric = FabricClient::new(http.clone());
    let powerbi = PowerBiClient::new(http);
    let model = fabric
        .find_item(&ws, "SemanticModel", MODEL)
        .expect("find the model")
        .expect("the cross-engine test deployed the model");
    let transport = ExecuteQueriesTransport::new(powerbi, &ws, &model.id);
    let out = home()
        .join(".rayfin-migrate")
        .join("out")
        .join("pe")
        .join("shared");
    std::fs::create_dir_all(&out).expect("the output directory");

    let mut observed = BTreeMap::new();
    let mut record = BTreeMap::new();
    let mut problems = Vec::new();
    for case in cases() {
        let mut texts = vec![
            ("shared", query(&case, &case.shared)),
            ("full", query(&case, &case.full)),
        ];
        if case.raises {
            texts.push(("counter", query(&case, &case.counter)));
        }
        let mut entry = serde_json::Map::new();
        for (form, text) in &texts {
            let result = transport.execute(&DaxQuery::new(text.clone()));
            eprintln!(
                "{} {form}: {}",
                case.key,
                result.as_ref().map_or_else(
                    |e| format!("raises: {e}"),
                    |r| format!("{} rows", r.rows.len())
                )
            );
            let value = match &result {
                Ok(r) => json!({ "query": text, "rows": rows(r) }),
                Err(e) => json!({ "query": text, "error": e.to_string() }),
            };
            entry.insert((*form).to_owned(), value);
        }
        let full = outcome(&entry["full"]);
        if full == json!("raises") {
            problems.push(format!("{}: the text written in full raised", case.key));
        }
        if case.raises {
            if outcome(&entry["counter"]) != json!("raises") {
                problems.push(format!(
                    "{}: the counter-case did not raise, so the case proves nothing",
                    case.key
                ));
            }
        } else if outcome(&entry["shared"]) != full {
            problems.push(format!(
                "{}: a variable that cannot raise changed the rows",
                case.key
            ));
        }
        let kept: BTreeMap<&str, Value> = entry
            .iter()
            .map(|(form, v)| (form.as_str(), outcome(v)))
            .collect();
        record.insert(case.key.to_owned(), json!(kept));
        observed.insert(case.key.to_owned(), Value::Object(entry));
    }
    let observed = serde_json::to_string_pretty(&observed).expect("json") + "\n";
    std::fs::write(out.join("observed.json"), observed).expect("write the observed values");

    let path = record_path();
    let text = serde_json::to_string_pretty(&record).expect("json") + "\n";
    if std::env::var("RFM_SHARED_RECORD").is_ok_and(|v| v == "1") {
        std::fs::write(&path, &text).expect("write the record");
        eprintln!("recorded {}", path.display());
    } else {
        let recorded = std::fs::read_to_string(&path).expect("the record exists");
        let recorded: BTreeMap<String, Value> =
            serde_json::from_str(&recorded).expect("the record is JSON");
        for (key, now) in &record {
            if recorded.get(key) != Some(now) {
                problems.push(format!("{key}: differs from the record"));
            }
        }
    }
    assert!(problems.is_empty(), "{problems:#?}");
}
