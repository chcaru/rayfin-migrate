//! Value comparisons on wholly invented evidence.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::disallowed_types,
    clippy::disallowed_methods,
    reason = "synthetic input and assertions"
)]

use rfm_ir::gates::{G1Class, ReportVisualOutcome as Outcome, ReportVisualReason as Reason};
use rfm_powerbi::comparison::{
    Candidate, Capture, CaptureIssue, Error, NativeTable, Projection, compare_visual, projection_id,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

#[path = "report_comparison/conformance.rs"]
mod conformance;

#[path = "report_comparison/join.rs"]
mod join;

#[path = "report_comparison/values.rs"]
mod values;

fn signed(state: &Value) -> String {
    let values = state
        .as_object()
        .unwrap()
        .iter()
        .map(|(k, v)| (k.clone(), v["value"].clone()));
    Sha256::digest(serde_json::to_vec(&Value::Object(values.collect())).unwrap())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn sample(ty: &str, values: &[Value]) -> Value {
    let state = json!({
        "mode":{"basis":"fromDefinition","value":"savedOpen"},
        "filters":{"basis":"observed","value":[]},"slicers":{"basis":"observed","value":[]},
        "viewport":{"basis":"observed","value":[800,600]},
        "locale":{"basis":"observed","value":"en-US"},"sort":{"basis":"observed","value":[]},
        "drill":{"basis":"observed","value":[]},"securityContext":{"basis":"observed","value":"toy"}
    });
    let rows: Vec<_> = values
        .iter()
        .enumerate()
        .map(|(i, v)| json!({"role":"detail","level":null,"cells":[format!("k{i}"),v]}))
        .collect();
    json!({
        "version":1,"source":"powerBi","report":{"id":"toy","revision":"a".repeat(64)},
        "model":{"id":"toy-model","revision":"b".repeat(64),"dataEpoch":"toy-data"},
        "idForm":"fixtureAlias","capturedAt":"2026-01-01T00:00:00Z",
        "adapter":{"version":"1","decoder":"v1"},"completed":true,
        "pages":[{"pageId":"page","stateKey":signed(&state),"state":state,"sdkVisualCount":1,
        "visuals":[{"sdkVisualId":"visual","kind":"tableEx","status":"comparable","reason":null,
        "columns":[{"id":"key","type":"text","role":"key"},{"id":"m","type":ty,"role":"measure"}],
        "grainKeys":["key"],"rows":rows,
        "window":{"mode":"complete","offset":0,"shownDetailRows":rows.len(),"totalDetailRows":rows.len(),
            "sort":[],"requested":null,"basis":"noReduction"},
        "provenance":{"channel":"pageResult","binding":"exactOwner","observedAt":"2026-01-01T00:00:00Z"}}]}]
    })
}

fn vis(input: &mut Value) -> &mut Value {
    &mut input["pages"][0]["visuals"][0]
}

fn record(value: &Value) -> Capture {
    parse(value).unwrap()
}

fn parse(value: &Value) -> Result<Capture, rfm_powerbi::comparison::Error> {
    Capture::parse(&serde_json::to_vec(value).unwrap())
}

fn candidate(value: &Value, full_count: Option<usize>) -> Candidate {
    Candidate::Complete {
        table: NativeTable::from_capture(&record(value).pages()[0].visuals()[0]).unwrap(),
        full_count,
    }
}

fn judge(
    left: &Value,
    right: &Value,
    count: Option<usize>,
) -> rfm_powerbi::comparison::VisualComparison {
    compare_visual(
        Some(&record(left).pages()[0].visuals()[0]),
        candidate(right, count),
    )
}

fn assert_issue(input: &Value, expected: CaptureIssue) {
    let error = parse(input).unwrap_err();
    assert_eq!(error.issue(), Some(expected), "{error}");
}

#[test]
fn v1_envelope_is_refused_by_name_before_shape() {
    let mut input = sample("i64", &[]);
    input["version"] = json!(256);
    input["futureField"] = json!(true);
    assert_issue(&input, CaptureIssue::Envelope);
}

#[test]
fn exact_real_key_is_compared_to_an_independent_native_value() {
    use rfm_ir::gates::Cell;
    use rfm_powerbi::comparison::{Column, ColumnRole, NativeRow, NativeType, RowRole};
    let mut input = sample("i64", &[json!("1")]);
    vis(&mut input)["columns"][0]["type"] = json!("f64");
    vis(&mut input)["rows"][0]["cells"][0] = json!("1.1000000000000005");
    let capture = record(&input);
    let reference = &capture.pages()[0].visuals()[0];
    for (real, outcome) in [
        (1.100_000_000_000_000_5, Outcome::ProducedValuesMatched),
        (1.100_000_000_000_000_3, Outcome::ProducedValuesFailed),
    ] {
        let table = NativeTable::new(
            vec![
                Column {
                    id: "key".into(),
                    role: ColumnRole::Key,
                    ty: NativeType::F64,
                },
                Column {
                    id: "m".into(),
                    role: ColumnRole::Measure,
                    ty: NativeType::I64,
                },
            ],
            vec![NativeRow {
                role: RowRole::Detail,
                level: Default::default(),
                cells: vec![Cell::Real(real), Cell::Integer(1)],
            }],
        )
        .unwrap();
        let verdict = compare_visual(
            Some(reference),
            Candidate::Complete {
                table,
                full_count: None,
            },
        );
        assert_eq!(verdict.outcome, outcome, "{real}");
    }
}

#[test]
fn malformed_native_cells_hold_by_name() {
    let good = sample("i64", &[json!("1")]);
    for (ty, value) in [
        ("f64", json!(1.100_000_000_000_000_5)),
        ("f64", json!("NaN")),
        ("f64", json!("inf")),
        ("f64", json!("-Infinity")),
        ("f64", json!("1e-400")),
        ("dateTime", json!("2026-01-01T00:00:00.12Z")),
        ("dateTime", json!("2026-01-01T00:00:00+00:00")),
        ("dateTime", json!("2026-01-01 00:00:00")),
        ("dateTime", json!("2026-01-01T24:00:00")),
        ("date", json!("2026-02-29")),
        ("i64", json!("+1")),
        ("i64", json!("-0")),
        ("i64", json!("9223372036854775808")),
        ("i64", json!(1)),
        ("decimal4", json!(1)),
    ] {
        let result = judge(&sample(ty, std::slice::from_ref(&value)), &good, None);
        assert_eq!(
            (result.outcome, result.reasons.as_slice()),
            (Outcome::ProducedNotCompared, &[Reason::UnsupportedType][..]),
            "{ty}: {value}"
        );
    }
}

#[test]
fn native_real_has_one_wire_spelling() {
    canonical_native_spelling(
        "f64",
        &["0", "100000", "0.00001"],
        &["-0", "1e5", "1e+5", "1.0", "1E5", "1e-05"],
    );
}

#[test]
fn native_datetime_has_one_wire_spelling() {
    canonical_native_spelling(
        "dateTime",
        &["2026-01-01T00:00:00", "2026-01-01T00:00:00.001"],
        &["2026-01-01T00:00:00.000", "2026-01-01T00:00:00.1"],
    );
}

fn canonical_native_spelling(ty: &str, canonical: &[&str], refused: &[&str]) {
    for &value in canonical {
        let input = sample(ty, &[json!(value)]);
        assert_eq!(
            judge(&input, &input, None).outcome,
            Outcome::ProducedValuesMatched
        );
    }
    let good = sample(ty, &[json!(canonical[0])]);
    for &value in refused {
        let input = sample(ty, &[json!(value)]);
        let result = judge(&input, &good, None);
        assert_eq!(result.reasons, [Reason::UnsupportedType], "{value}");
        let mut state = good.clone();
        state["pages"][0]["state"]["filters"]["value"] = json!([
            {"scope":"page","ownerId":"page","fieldId":"a","type":ty,"op":"in","values":[value]}
        ]);
        state["pages"][0]["stateKey"] = json!(signed(&state["pages"][0]["state"]));
        assert_issue(&state, CaptureIssue::AmbiguousState);
    }
}

#[test]
fn absent_and_null_column_types_hold_only_that_visual() {
    let good = sample("i64", &[json!("1")]);
    for missing in [true, false] {
        let mut bad = good.clone();
        let column = vis(&mut bad)["columns"][1].as_object_mut().unwrap();
        if missing {
            column.remove("type");
        } else {
            column.insert("type".to_owned(), Value::Null);
        }
        let unaffected = good["pages"][0]["visuals"][0].clone();
        vis(&mut bad)["sdkVisualId"] = json!("unread");
        bad["pages"][0]["visuals"]
            .as_array_mut()
            .unwrap()
            .push(unaffected);
        bad["pages"][0]["sdkVisualCount"] = json!(2);
        let capture = record(&bad);
        let visuals = capture.pages()[0].visuals();
        let result = compare_visual(Some(&visuals[0]), Candidate::Held(Reason::QueryNotRun));
        assert_eq!(result.outcome, Outcome::ProducedNotCompared);
        assert_eq!(result.reasons, [Reason::UnsupportedType]);
        assert_eq!(
            compare_visual(Some(&visuals[1]), candidate(&good, None)).outcome,
            Outcome::ProducedValuesMatched
        );
    }
}

#[test]
fn impossible_visual_shapes_are_refused() {
    let mut empty_schema = sample("i64", &[]);
    vis(&mut empty_schema)["columns"] = json!([]);
    vis(&mut empty_schema)["grainKeys"] = json!([]);
    assert_issue(&empty_schema, CaptureIssue::VisualShape);

    let mut no_keys = sample("i64", &[json!("1"), json!("2")]);
    vis(&mut no_keys)["columns"] = json!([{"id":"m","type":"i64","role":"measure"}]);
    vis(&mut no_keys)["grainKeys"] = json!([]);
    vis(&mut no_keys)["rows"] = json!([
        {"role":"detail","level":null,"cells":["1"]},
        {"role":"detail","level":null,"cells":["2"]}
    ]);
    assert_issue(&no_keys, CaptureIssue::VisualShape);

    for (role, level, first_key) in [
        ("grandTotal", Value::Null, Value::Null),
        ("subtotal", json!(["key"]), json!("k0")),
    ] {
        let mut duplicate = sample("i64", &[]);
        let visual = vis(&mut duplicate);
        visual["columns"]
            .as_array_mut()
            .unwrap()
            .push(json!({"id":"key2","type":"text","role":"key"}));
        visual["grainKeys"] = json!(["key", "key2"]);
        visual["rows"] = json!([
            {"role":role,"level":level,"cells":[first_key,"1",null]},
            {"role":role,"level":level,"cells":[first_key,"2",null]}
        ]);
        assert_issue(&duplicate, CaptureIssue::VisualShape);
    }
}

#[test]
fn state_and_window_must_agree_in_both_directions() {
    let good = sample("i64", &[json!("1")]);
    let order = json!([{"columnId":"key","direction":"asc"}]);
    let mut missing_in_state = good.clone();
    vis(&mut missing_in_state)["window"]["sort"] = order.clone();
    let mut empty_in_window = good.clone();
    let page = &mut empty_in_window["pages"][0];
    page["state"]["sort"]["value"] = json!([{"visualId":"visual","keys":order}]);
    page["stateKey"] = json!(signed(&page["state"]));
    for input in [&missing_in_state, &empty_in_window] {
        let capture = record(input);
        assert!(capture.pages()[0].certified_state().is_none());
    }
}

#[test]
fn strict_record_refusals() {
    let base = sample("i64", &[json!("1")]);
    use CaptureIssue::{Envelope, Inventory, Provenance, VisualShape, WindowMetadata};
    for (path, value, issue) in [
        ("/version", json!(2), Envelope),
        ("/source", json!("other"), Envelope),
        ("/completed", json!(false), Envelope),
        ("/adapter/version", json!("2"), Envelope),
        ("/adapter/decoder", json!("other"), Envelope),
        ("/capturedAt", json!("2026-01-01T00:00:00"), Envelope),
        ("/pages", json!([]), Inventory),
        (
            "/pages",
            json!(vec![base["pages"][0].clone(); 2]),
            Inventory,
        ),
        ("/report/revision", json!("A".repeat(64)), Envelope),
        ("/model/id", json!(""), Envelope),
        ("/pages/0/pageId", json!(""), Inventory),
        ("/pages/0/sdkVisualCount", json!(2), Inventory),
        (
            "/pages/0/visuals/0/reason",
            json!("unknownShape"),
            VisualShape,
        ),
        ("/pages/0/visuals/0/status", json!("failed"), VisualShape),
        ("/pages/0/visuals/0/grainKeys", json!([]), VisualShape),
        (
            "/pages/0/visuals/0/rows/0/cells",
            json!(["short"]),
            VisualShape,
        ),
        (
            "/pages/0/visuals/0/rows/0/role",
            json!("grandTotal"),
            VisualShape,
        ),
        (
            "/pages/0/visuals/0/rows/0/role",
            json!("subtotal"),
            VisualShape,
        ),
        (
            "/pages/0/visuals/0/provenance/binding",
            json!("none"),
            Provenance,
        ),
        (
            "/pages/0/visuals/0/provenance/observedAt",
            json!("2026-01-02T00:00:00Z"),
            Provenance,
        ),
        (
            "/pages/0/visuals/0/provenance/observedAt",
            json!("2026-01-01T00:00:00"),
            Provenance,
        ),
        (
            "/pages/0/visuals/0/window/shownDetailRows",
            json!(2),
            WindowMetadata,
        ),
        (
            "/pages/0/visuals/0/window/totalDetailRows",
            json!(0),
            WindowMetadata,
        ),
        ("/pages/0/visuals/0/window/offset", json!(1), WindowMetadata),
        (
            "/pages/0/visuals/0/window/sort",
            json!([{"columnId":"absent","direction":"asc"}]),
            WindowMetadata,
        ),
        ("/pages/0/visuals/0/columns/1/id", json!("key"), VisualShape),
    ] {
        let mut bad = base.clone();
        *bad.pointer_mut(path).unwrap() = value;
        assert_issue(&bad, issue);
    }
    let mut unbound = base.clone();
    vis(&mut unbound)["provenance"]["binding"] = json!("none");
    vis(&mut unbound)["provenance"]["observedAt"] = Value::Null;
    assert!(matches!(
        parse(&unbound),
        Err(Error::Located {
            issue: Provenance,
            page: 0,
            visual: Some(0)
        })
    ));

    let mut no_data = base.clone();
    vis(&mut no_data)["status"] = json!("noData");
    vis(&mut no_data)["reason"] = json!("bothTablesEmpty");
    assert_issue(&no_data, VisualShape);

    let mut bad = base.clone();
    let second = vis(&mut bad).clone();
    bad["pages"][0]["visuals"]
        .as_array_mut()
        .unwrap()
        .push(second);
    bad["pages"][0]["sdkVisualCount"] = json!(2);
    assert_issue(&bad, Inventory);
    for path in [
        "",
        "/pages/0/state",
        "/pages/0/visuals/0",
        "/pages/0/visuals/0/window",
    ] {
        bad = base.clone();
        bad.pointer_mut(path).unwrap()["unknown"] = json!(false);
        assert!(matches!(parse(&bad), Err(Error::Json)), "{path}");
    }
    let duplicate = base
        .to_string()
        .replace("\"role\":\"key\"", "\"role\":\"key\",\"role\":\"key\"");
    assert!(
        matches!(
            Capture::parse(duplicate.as_bytes()),
            Err(Error::JsonAt { .. })
        ),
        "nested duplicate keys"
    );
}

#[test]
fn malformed_status_and_window_metadata_are_refused() {
    let base = sample("i64", &[]);
    for (status, reason, window, issue) in [
        (
            "windowed",
            "captureFailed",
            base["pages"][0]["visuals"][0]["window"].clone(),
            CaptureIssue::VisualShape,
        ),
        (
            "unknownShape",
            "captureFailed",
            Value::Null,
            CaptureIssue::VisualShape,
        ),
        (
            "noData",
            "captureFailed",
            base["pages"][0]["visuals"][0]["window"].clone(),
            CaptureIssue::VisualShape,
        ),
        (
            "noData",
            "bothTablesEmpty",
            Value::Null,
            CaptureIssue::VisualShape,
        ),
        (
            "failed",
            "captureFailed",
            base["pages"][0]["visuals"][0]["window"].clone(),
            CaptureIssue::VisualShape,
        ),
        ("failed", "unbound", Value::Null, CaptureIssue::Provenance),
        (
            "failed",
            "ambiguousResult",
            Value::Null,
            CaptureIssue::Provenance,
        ),
    ] {
        let mut bad = base.clone();
        let visual = vis(&mut bad);
        visual["status"] = json!(status);
        visual["reason"] = json!(reason);
        visual["window"] = window;
        assert_issue(&bad, issue);
    }

    let mut bad = sample("i64", &[json!("1")]);
    let visual = vis(&mut bad);
    visual["status"] = json!("unknownShape");
    visual["reason"] = json!("unknownShape");
    visual["window"] = Value::Null;
    assert_issue(&bad, CaptureIssue::VisualShape);

    let mut prefix = sample("i64", &[json!("1")]);
    vis(&mut prefix)["window"] = json!({"mode":"prefix","offset":0,"shownDetailRows":1,
        "totalDetailRows":2,"sort":null,"requested":null,"basis":null});
    for (field, value) in [
        ("offset", json!(1)),
        ("basis", json!("noReduction")),
        ("requested", json!({"kind":"Sample","count":0})),
        (
            "sort",
            json!([{"columnId":"key","direction":"asc"},{"columnId":"key","direction":"desc"}]),
        ),
    ] {
        let mut bad = prefix.clone();
        vis(&mut bad)["window"][field] = value;
        assert_issue(&bad, CaptureIssue::WindowMetadata);
    }
    vis(&mut prefix)["window"]["mode"] = json!("unknown");
    vis(&mut prefix)["window"]["basis"] = json!("noReduction");
    assert_issue(&prefix, CaptureIssue::WindowMetadata);
}

#[test]
fn invalid_subtotal_levels_are_refused() {
    let mut base = sample("i64", &[]);
    let visual = vis(&mut base);
    for key in ["second", "third"] {
        visual["columns"]
            .as_array_mut()
            .unwrap()
            .push(json!({"id":key,"type":"text","role":"key"}));
        visual["grainKeys"].as_array_mut().unwrap().push(json!(key));
    }
    for level in [
        json!([]),
        json!(["key", "second", "third"]),
        json!(["key", "key"]),
        json!(["absent"]),
    ] {
        let mut bad = base.clone();
        vis(&mut bad)["rows"] =
            json!([{"role":"subtotal","level":level,"cells":[null,"1",null,null]}]);
        assert_issue(&bad, CaptureIssue::VisualShape);
    }
}

#[test]
fn bounded_before_decode() {
    let too_large = vec![b' '; 16 * 1024 * 1024 + 1];
    assert!(matches!(
        Capture::parse(&too_large),
        Err(rfm_powerbi::comparison::Error::Capture(CaptureIssue::Limit))
    ));
    let mut bad = sample("i64", &[]);
    vis(&mut bad)["rows"] = json!(vec![0; 20_001]);
    assert!(matches!(
        parse(&bad),
        Err(rfm_powerbi::comparison::Error::Capture(CaptureIssue::Limit))
    ));
    let base = sample("i64", &[]);
    let mut bad = base.clone();
    bad["pages"] = json!(vec![base["pages"][0].clone(); 129]);
    assert_issue(&bad, CaptureIssue::Limit);
    bad = base.clone();
    bad["pages"][0]["visuals"] = json!(vec![base["pages"][0]["visuals"][0].clone(); 513]);
    assert_issue(&bad, CaptureIssue::Limit);
    bad = base.clone();
    vis(&mut bad)["columns"] = json!(vec![0; 65]);
    assert_issue(&bad, CaptureIssue::Limit);
    bad = base.clone();
    vis(&mut bad)["grainKeys"] = json!(vec!["key"; 65]);
    assert_issue(&bad, CaptureIssue::Limit);
    assert_eq!(
        Capture::parse(format!("{{\"{}\":null}}", "x".repeat(65_537)).as_bytes())
            .unwrap_err()
            .issue(),
        Some(CaptureIssue::Limit)
    );
    bad = base.clone();
    vis(&mut bad)["rows"] = json!(vec![json!({"cells":[]}); 10_001]);
    let copy = vis(&mut bad).clone();
    bad["pages"][0]["visuals"]
        .as_array_mut()
        .unwrap()
        .push(copy);
    assert_issue(&bad, CaptureIssue::Limit);
    bad = base;
    vis(&mut bad)["reason"] = json!("a".repeat(65_537));
    assert_issue(&bad, CaptureIssue::Limit);
    let dense = format!("[{},0]", "0,".repeat(19_999).trim_end_matches(','));
    let nodes = format!("[{},[]]", (dense + ",").repeat(75).trim_end_matches(','));
    assert_eq!(
        Capture::parse(nodes.as_bytes()).unwrap_err().issue(),
        Some(CaptureIssue::Limit)
    );
}

#[test]
fn capture_errors_name_the_position_without_showing_content() {
    let invalid = Capture::parse(b"{\n \"invented-key\": }").unwrap_err();
    assert!(invalid.to_string().contains("line 2, column"));
    assert!(!invalid.to_string().contains("invented-key"));

    let mut bad = sample("i64", &[json!("1")]);
    vis(&mut bad)["rows"][0]["cells"] = json!(vec![0; 65]);
    let error = parse(&bad).unwrap_err();
    assert_eq!(error.issue(), Some(CaptureIssue::Limit));
    assert!(error.to_string().contains("zero-based page 0, visual 0"));
}

#[test]
fn state_certification_and_key() {
    let base = sample("i64", &[json!("1")]);
    for part in ["filters", "slicers", "sort", "drill", "securityContext"] {
        let mut bad = base.clone();
        bad["pages"][0]["state"][part]["basis"] = json!("fromDefinition");
        assert_eq!(record(&bad).pages()[0].unsupported_state_part(), Some(part));
        assert_eq!(
            judge(&bad, &base, None).reasons,
            [Reason::UnsupportedState],
            "{part}"
        );
    }
    let mut bad = base.clone();
    bad["pages"][0]["state"]["viewport"]["value"] = json!([801, 600]);
    assert_issue(&bad, CaptureIssue::StateKey);
    for (part, value) in [
        ("mode", json!("other")),
        ("viewport", json!([0, 600])),
        ("locale", json!("en--US")),
        ("securityContext", json!("")),
        ("slicers", json!(["unknown"])),
        ("drill", json!(["unknown"])),
        (
            "filters",
            json!([{"scope":"page","ownerId":"page","fieldId":"a","type":"text","op":"notIn","values":["x"]}]),
        ),
        (
            "filters",
            json!([{"scope":"unknown","ownerId":"page","fieldId":"a","type":"text","op":"in","values":["x"]}]),
        ),
        (
            "filters",
            json!([{"scope":"page","ownerId":"incorrect","fieldId":"a","type":"text","op":"in","values":["x"]}]),
        ),
        (
            "filters",
            json!([{"scope":"report","ownerId":"page","fieldId":"a","type":"text","op":"in","values":["x"]}]),
        ),
        (
            "filters",
            json!([{"scope":"visual","ownerId":"page","fieldId":"a","type":"text","op":"in","values":["x"]}]),
        ),
        (
            "filters",
            json!([{"scope":"page","ownerId":"page","fieldId":"a","type":"i64","op":"in","values":["x"]}]),
        ),
        (
            "filters",
            json!([{"scope":"page","ownerId":"page","fieldId":"a","type":"text","op":"in","values":[]}]),
        ),
        (
            "filters",
            json!([{"scope":"page","ownerId":"page","fieldId":"a","type":"future","op":"in","values":["x"]}]),
        ),
        (
            "sort",
            json!([{"visualId":"absent","keys":[{"columnId":"key","direction":"asc"}]}]),
        ),
        ("sort", json!([{"visualId":"visual","keys":[]}])),
    ] {
        bad = base.clone();
        bad["pages"][0]["state"][part]["value"] = value;
        bad["pages"][0]["stateKey"] = json!(signed(&bad["pages"][0]["state"]));
        assert_eq!(
            judge(&bad, &base, None).reasons,
            [Reason::UnsupportedState],
            "{part}"
        );
    }
}

#[test]
fn capture_requires_the_sort_state_part() {
    let mut doc = sample("i64", &[json!("1")]);
    assert!(record(&doc).pages()[0].certified_state().is_some());
    doc["pages"][0]["state"]
        .as_object_mut()
        .unwrap()
        .remove("sort");
    assert!(matches!(
        parse(&doc),
        Err(rfm_powerbi::comparison::Error::Json)
    ));
}

#[test]
fn ambiguous_state_refuses_nested_and_repeated_members_and_repeated_sort_keys() {
    let base = sample("i64", &[json!("1")]);
    for (part, value) in [
        (
            "filters",
            json!([{"scope":"page","ownerId":"page","fieldId":"a\n","type":"text","op":"in","values":["x"]}]),
        ),
        (
            "sort",
            json!([{"visualId":"visual","keys":[{"columnId":"key","direction":"asc"}]},
                {"visualId":"visual","keys":[{"columnId":"key","direction":"desc"}]}]),
        ),
        (
            "filters",
            json!([{"scope":"page","ownerId":"page","fieldId":"a","type":"text","op":"in","values":[{}]}]),
        ),
        (
            "filters",
            json!([{"scope":"page","ownerId":"page","fieldId":"a","type":"text","op":"in","values":["a","a"]}]),
        ),
        (
            "filters",
            json!([{"scope":"page","ownerId":"page","fieldId":"a","type":"dateTime","op":"in","values":["2026-01-01T00:00:00.000","2026-01-01T00:00:00"]}]),
        ),
        (
            "sort",
            json!([{"visualId":"visual","keys":[{"columnId":"key","direction":"asc"},{"columnId":"key","direction":"desc"}]}]),
        ),
    ] {
        let mut bad = base.clone();
        bad["pages"][0]["state"][part]["value"] = value;
        assert_issue(&bad, CaptureIssue::AmbiguousState);
    }
}

#[test]
fn state_canonical_order() {
    let mut base = sample("i64", &[json!("1")]);
    base["pages"][0]["state"]["filters"]["value"] = json!([
        {"scope":"page","ownerId":"page","fieldId":"a","type":"text","op":"in","values":["A","B"]},
        {"scope":"page","ownerId":"page","fieldId":"b","type":"text","op":"in","values":["C"]},
    ]);
    let sort = json!([
        {"columnId":"key","direction":"desc"},{"columnId":"m","direction":"asc"}]);
    base["pages"][0]["state"]["sort"]["value"] = json!([{"visualId":"visual","keys":sort}]);
    vis(&mut base)["window"]["sort"] = sort;
    base["pages"][0]["stateKey"] = json!(signed(&base["pages"][0]["state"]));
    let filters = base["pages"][0]["state"]["filters"]["value"]
        .as_array_mut()
        .unwrap();
    filters[0]["values"].as_array_mut().unwrap().reverse();
    filters.reverse();
    assert!(
        parse(&base).is_ok(),
        "conjunctions and membership sets are unordered"
    );
    base["pages"][0]["state"]["sort"]["value"][0]["keys"]
        .as_array_mut()
        .unwrap()
        .reverse();
    assert_issue(&base, CaptureIssue::StateKey);
}

#[test]
fn caller_can_read_certified_state_and_hash_an_independent_one() {
    use rfm_powerbi::comparison::{Basis, Part, State};

    let input = sample("i64", &[json!("1")]);
    let capture = record(&input);
    let page = &capture.pages()[0];
    let read = page.certified_state().unwrap();
    assert_eq!(read.viewport.value, [800, 600]);
    let expected = State {
        mode: Part {
            basis: Basis::FromDefinition,
            value: "savedOpen".into(),
        },
        filters: Part {
            basis: Basis::Observed,
            value: vec![],
        },
        slicers: Part {
            basis: Basis::Observed,
            value: vec![],
        },
        viewport: Part {
            basis: Basis::Observed,
            value: [800, 600],
        },
        locale: Part {
            basis: Basis::Observed,
            value: "en-US".into(),
        },
        sort: Part {
            basis: Basis::Observed,
            value: vec![],
        },
        drill: Part {
            basis: Basis::Observed,
            value: vec![],
        },
        security_context: Part {
            basis: Basis::Observed,
            value: "toy".into(),
        },
    };
    assert_eq!(expected.key().unwrap(), page.state_key());
    let mut other = expected;
    other.viewport.value[0] = 900;
    assert_ne!(other.key().unwrap(), page.state_key());
    let mut unobserved = input;
    unobserved["pages"][0]["state"]["sort"]["basis"] = json!("fromDefinition");
    assert!(record(&unobserved).pages()[0].certified_state().is_none());
}

#[test]
fn writer_can_reproduce_the_state_key_with_real_members_and_visual_order() {
    let mut input = sample("i64", &[json!("1")]);
    let page = &mut input["pages"][0];
    let mut second_visual = page["visuals"][0].clone();
    second_visual["sdkVisualId"] = json!("a");
    second_visual["window"]["sort"] = Value::Null;
    page["visuals"].as_array_mut().unwrap().push(second_visual);
    page["sdkVisualCount"] = json!(2);
    page["visuals"][0]["window"]["sort"] = Value::Null;
    page["state"]["filters"]["value"] = json!([{
        "scope":"page","ownerId":"page","fieldId":"[\"group\",\"T\",\"F\",null]","type":"f64","op":"in",
        "values":["0.0000000001","1.1000000000000005"]
    }]);
    page["state"]["sort"]["value"] = json!([
        {"visualId":"visual","keys":[{"columnId":"key","direction":"asc"}]},
        {"visualId":"a","keys":[{"columnId":"m","direction":"desc"}]}
    ]);
    page["stateKey"] = json!("caa41eea7a194544e28ec59521f4cdce8a5dd5a80e93f7f2c8c884f2e147144b");
    assert!(record(&input).pages()[0].certified_state().is_some());
}

#[test]
fn unproved_completeness_is_refused() {
    let base = sample("i64", &[json!("1")]);
    for (basis, requested) in [
        ("engineMark", Value::Null),
        ("noReduction", json!({"kind":"Sample","count":null})),
        ("belowCount", json!({"kind":"Top","count":20})),
    ] {
        let mut bad = base.clone();
        vis(&mut bad)["window"]["basis"] = json!(basis);
        vis(&mut bad)["window"]["requested"] = requested;
        assert_issue(&bad, CaptureIssue::UncertifiedCompleteness);
    }
    let mut absent = base;
    vis(&mut absent)["window"]["basis"] = Value::Null;
    assert_issue(&absent, CaptureIssue::WindowMetadata);
}

#[test]
fn empty_requires_two_read_tables() {
    let mut left = sample("i64", &[]);
    let right = left.clone();
    let v = vis(&mut left);
    for field in ["columns", "grainKeys"] {
        v[field] = json!([]);
    }
    v["status"] = json!("noData");
    v["reason"] = json!("bothTablesEmpty");
    let empty = judge(&left, &right, None);
    assert_eq!(
        (empty.outcome, empty.reasons),
        (Outcome::ProducedNotCompared, vec![Reason::BothTablesEmpty])
    );
    let nonempty = judge(&left, &sample("i64", &[json!("1")]), None);
    assert_eq!(
        (nonempty.outcome, nonempty.reasons),
        (
            Outcome::ProducedValuesFailed,
            vec![Reason::Mismatch(G1Class::RowCount)]
        )
    );
}

#[test]
fn unread_candidate_is_not_empty() {
    let mut left = sample("i64", &[]);
    let v = vis(&mut left);
    v["status"] = json!("noData");
    v["reason"] = json!("bothTablesEmpty");
    let unread = compare_visual(
        Some(&record(&left).pages()[0].visuals()[0]),
        Candidate::Held(Reason::QueryNotRun),
    );
    assert_eq!(unread.outcome, Outcome::ProducedNotCompared);
    assert_eq!(unread.reasons, [Reason::QueryNotRun]);
}

#[test]
fn fixture_identifiers() {
    let fixture =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/invented_comparison");
    let path = fixture.join("capture.json");
    let raw = std::fs::read(&path).unwrap();
    let capture = Capture::read(&path).unwrap();
    let value: Value = serde_json::from_slice(&raw).unwrap();
    assert_eq!(value["idForm"], "fixtureAlias");
    assert_eq!(capture.report_id(), "Invented.Report");
    assert_eq!(capture.model_id(), "Invented.SemanticModel");
    assert!(capture.is_fixture());
    assert_eq!(capture.data_epoch(), "invented-fixture-no-live-refresh");
    for page in capture.pages() {
        let dir = fixture
            .join("Invented.Report")
            .join("definition/pages")
            .join(page.id());
        let definition: Value =
            serde_json::from_slice(&std::fs::read(dir.join("page.json")).unwrap()).unwrap();
        let filters = page.observed_filters().unwrap();
        let [filter] = filters else {
            panic!("expected one filter on the invented page");
        };
        assert_eq!(filter.ty, "text");
        let predicate = &definition["filterConfig"]["filters"][0];
        let field = &predicate["field"]["Column"];
        assert_eq!(filter.owner_id, definition["name"]);
        assert_eq!(
            filter.field_id,
            projection_id(
                field["Expression"]["SourceRef"]["Entity"].as_str().unwrap(),
                field["Property"].as_str().unwrap(),
                Projection::Group
            )
        );
        assert_eq!((filter.scope.as_str(), filter.op.as_str()), ("page", "in"));
        let members = predicate["filter"]["Where"][0]["Condition"]["In"]["Values"]
            .as_array()
            .unwrap()
            .iter()
            .map(|member| {
                json!(
                    member[0]["Literal"]["Value"]
                        .as_str()
                        .unwrap()
                        .trim_matches('\'')
                )
            })
            .collect::<Vec<_>>();
        assert_eq!(filter.values, members);
        assert_eq!(
            page.visuals().len(),
            std::fs::read_dir(dir.join("visuals")).unwrap().count()
        );
        for (index, visual) in page.visuals().iter().enumerate() {
            let pbir: Value = serde_json::from_slice(
                &std::fs::read(dir.join("visuals").join(visual.id()).join("visual.json")).unwrap(),
            )
            .unwrap();
            assert_eq!(pbir["name"], visual.id());
            assert_eq!(pbir["visual"]["visualType"], visual.kind());
            let query = &pbir["visual"]["query"];
            let project_id = |field: &Value| {
                let (node, projection) = if field["Column"].is_object() {
                    (&field["Column"], Projection::Group)
                } else {
                    (&field["Measure"], Projection::Measure)
                };
                projection_id(
                    node["Expression"]["SourceRef"]["Entity"].as_str().unwrap(),
                    node["Property"].as_str().unwrap(),
                    projection,
                )
            };
            let projections: Vec<_> = query["queryState"]
                .as_object()
                .unwrap()
                .values()
                .flat_map(|role| role["projections"].as_array().unwrap())
                .collect();
            let expected: std::collections::BTreeSet<_> = projections
                .iter()
                .map(|column| project_id(&column["field"]))
                .collect();
            let reference = &value["pages"][0]["visuals"][index];
            let actual: std::collections::BTreeSet<_> = reference["columns"]
                .as_array()
                .unwrap()
                .iter()
                .map(|column| column["id"].as_str().unwrap().to_owned())
                .collect();
            assert_eq!(actual, expected, "visual {}", visual.id());
            let expected_keys: std::collections::BTreeSet<_> = projections
                .iter()
                .filter(|column| column["field"]["Column"].is_object())
                .map(|column| project_id(&column["field"]))
                .collect();
            let actual_keys: std::collections::BTreeSet<_> = reference["grainKeys"]
                .as_array()
                .unwrap()
                .iter()
                .map(|key| key.as_str().unwrap().to_owned())
                .collect();
            assert_eq!(actual_keys, expected_keys);
            if visual.kind() == "tableEx" {
                let sort = query["sortDefinition"]["sort"].as_array().unwrap();
                let expected: Vec<_> = sort.iter().map(|key| json!({
                    "columnId": project_id(&key["field"]),
                    "direction": if key["direction"] == "Ascending" { "asc" } else { "desc" }
                })).collect();
                assert_eq!(reference["window"]["sort"], json!(expected));
                assert_eq!(
                    value["pages"][0]["state"]["sort"]["value"][0]["keys"],
                    json!(expected)
                );
            } else {
                assert!(query["sortDefinition"].is_null());
            }
        }
    }
}

#[test]
fn invented_record_values_and_windows_match_the_fixture_contract() {
    use rfm_ir::gates::Cell;
    use rfm_powerbi::comparison::{Column, ColumnRole, NativeRow, NativeType, RowRole};
    let capture =
        Capture::parse(include_bytes!("fixtures/invented_comparison/capture.json")).unwrap();
    let m = Column {
        id: projection_id("Invented", "Amount Total", Projection::Measure),
        role: ColumnRole::Measure,
        ty: NativeType::F64,
    };
    let key = Column {
        id: projection_id("Invented", "Bucket", Projection::Group),
        role: ColumnRole::Key,
        ty: NativeType::I64,
    };
    let row = |cells| NativeRow {
        role: RowRole::Detail,
        level: Default::default(),
        cells,
    };
    for visual in capture.pages()[0].visuals() {
        let (table, count) = match visual.kind() {
            "card" => (
                NativeTable::new(vec![m.clone()], vec![row(vec![Cell::Real(5197.681)])]).unwrap(),
                None,
            ),
            "clusteredColumnChart" | "lineChart" => (
                NativeTable::new(
                    vec![key.clone(), m.clone()],
                    [1730.991, 1732.0, 1734.69]
                        .into_iter()
                        .zip(0..)
                        .map(|(value, key)| row(vec![Cell::Integer(key), Cell::Real(value)]))
                        .collect(),
                )
                .unwrap(),
                Some(3),
            ),
            "tableEx" => {
                let result = compare_visual(Some(visual), Candidate::Held(Reason::QueryNotRun));
                assert_eq!(
                    (result.outcome, result.reasons),
                    (Outcome::ProducedNotCompared, vec![Reason::Windowed])
                );
                continue;
            }
            other => panic!("unexpected invented visual kind: {other}"),
        };
        if count.is_some() {
            let hold = compare_visual(
                Some(visual),
                Candidate::Complete {
                    table: table.clone(),
                    full_count: None,
                },
            );
            assert_eq!(
                (hold.outcome, hold.reasons),
                (
                    Outcome::ProducedNotCompared,
                    vec![Reason::CompletenessUndecided]
                )
            );
        }
        let result = compare_visual(
            Some(visual),
            Candidate::Complete {
                table,
                full_count: count,
            },
        );
        assert_eq!(
            (result.outcome, result.reasons),
            (Outcome::ProducedValuesMatched, vec![])
        );
    }
}
