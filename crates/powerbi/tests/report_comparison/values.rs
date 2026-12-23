use super::{candidate, judge, record, sample, signed, vis};
use rfm_ir::gates::{G1Class, ReportVisualOutcome as Outcome, ReportVisualReason as Reason};
use rfm_powerbi::comparison::{
    Candidate, NativeTable, Projection, SortKey, WindowCheck, compare_visual, projection_id,
};
use serde_json::{Value, json};

fn budget_pair() -> (Value, Value) {
    let mut a = sample("decimal4", &vec![json!("0"); 401]);
    let mut b = sample("f64", &vec![json!("2"); 401]);
    same_key(&mut a);
    same_key(&mut b);
    (a, b)
}

#[test]
fn native_full_budget_holds_under_the_shared_reason() {
    let (a, b) = budget_pair();
    assert_hold(&judge(&a, &b, None), Reason::MatchingUndecided);
}

#[test]
fn native_budget_does_not_hide_proved_failures() {
    let (a, b) = budget_pair();
    use G1Class::{ExtraGroups, MeasureValues, MissingGroups, RowCount};
    for class in [MissingGroups, ExtraGroups, RowCount, MeasureValues] {
        let (mut a, mut b) = (a.clone(), b.clone());
        match class {
            MissingGroups => {
                push_budget_row(&mut a, "detail", json!("left"), "1");
                push_budget_row(&mut b, "detail", json!("right"), "1");
            }
            ExtraGroups => push_budget_row(&mut b, "detail", json!("right"), "1"),
            RowCount => push_budget_row(&mut b, "detail", json!("one"), "2"),
            _ => {
                push_budget_row(&mut a, "grandTotal", Value::Null, "10000");
                push_budget_row(&mut b, "grandTotal", Value::Null, "2");
            }
        }
        let result = judge(&a, &b, None);
        assert_eq!(result.outcome, Outcome::ProducedValuesFailed, "{class:?}");
        assert!(
            result.reasons.contains(&Reason::Mismatch(class)),
            "{result:?}"
        );
        assert!(!result.reasons.contains(&Reason::MatchingUndecided));
    }
}

fn push_budget_row(input: &mut Value, role: &str, key: Value, value: &str) {
    let visual = vis(input);
    let rows = visual["rows"].as_array_mut().unwrap();
    rows.push(json!({"role":role,"level":null,"cells":[key,value]}));
    if role == "detail" {
        let count = rows.len();
        for field in ["shownDetailRows", "totalDetailRows"] {
            visual["window"][field] = json!(count);
        }
    }
}

#[test]
fn reduced_budget_holds_under_the_shared_reason() {
    let (mut a, mut b) = budget_pair();
    reduced(&mut a, "Sample");
    vis(&mut b)["rows"]
        .as_array_mut()
        .unwrap()
        .push(json!({"role":"detail","level":null,"cells":["other","3"]}));
    for field in ["shownDetailRows", "totalDetailRows"] {
        vis(&mut b)["window"][field] = json!(402);
    }
    assert_hold(&judge(&a, &b, Some(2)), Reason::MatchingUndecided);
}

#[test]
fn reduced_budget_does_not_hide_a_proved_difference() {
    let (mut a, mut b) = budget_pair();
    reduced(&mut a, "Sample");
    push_budget_row(&mut a, "detail", json!("missing"), "1");
    push_budget_row(&mut b, "detail", json!("other"), "3");
    push_budget_row(&mut b, "detail", json!("third"), "3");
    assert_hold(&judge(&a, &b, Some(3)), Reason::DiffersUnderReduction);
}

#[test]
fn unalignable_measure_keeps_independent_classes() {
    let a = sample("i64", &[json!("1"), json!("2")]);
    let b = sample("f64", &[json!("1.5")]);
    let result = judge(&a, &b, None);
    assert_eq!(result.outcome, Outcome::ProducedValuesFailed);
    assert_eq!(
        result.reasons,
        [G1Class::RowCount, G1Class::MissingGroups, G1Class::CellType].map(Reason::Mismatch)
    );
}

#[test]
fn unmatched_distinct_rows_within_the_same_group_are_named() {
    let mut a = sample("decimal4", &[json!("0"), json!("10000")]);
    let mut b = sample("f64", &[json!("0")]);
    same_key(&mut a);
    same_key(&mut b);
    for (a, b, class) in [(&a, &b, G1Class::MissingRows), (&b, &a, G1Class::ExtraRows)] {
        let result = judge(a, b, None);
        assert_eq!(result.outcome, Outcome::ProducedValuesFailed);
        assert_eq!(
            result.reasons,
            [G1Class::RowCount, class].map(Reason::Mismatch)
        );
    }
}

#[test]
fn unusable_cells_of_unsampled_groups_do_not_disprove_a_subset() {
    let mut a = sample("i64", &[json!("1")]);
    reduced(&mut a, "Sample");
    let b = sample("f64", &[json!("1"), json!("1.5")]);
    assert_hold(&judge(&a, &b, Some(2)), Reason::ReductionPossible);
}

#[test]
fn candidate_debug_does_not_print_values() {
    let a = sample("text", &[json!("invented-cell-not-for-debug")]);
    let candidate = candidate(&a, None);
    assert!(!format!("{candidate:?}").contains("invented-cell-not-for-debug"));
}

#[test]
fn first_n_budget_holds_the_diagnostic_under_the_shared_reason() {
    assert_eq!(
        first_n_budget(false),
        WindowCheck::NotComparedFor(Reason::MatchingUndecided)
    );
}

#[test]
fn first_n_budget_does_not_hide_a_wrong_total() {
    assert_eq!(first_n_budget(true), WindowCheck::Mismatched);
}

fn first_n_budget(wrong_total: bool) -> WindowCheck {
    let (mut a, mut b) = budget_pair();
    let sort = json!([{"columnId":"m","direction":"asc"}]);
    a["pages"][0]["state"]["sort"]["value"] = json!([{"visualId":"visual","keys":sort}]);
    a["pages"][0]["stateKey"] = json!(signed(&a["pages"][0]["state"]));
    vis(&mut a)["window"] = json!({"mode":"prefix","offset":0,"shownDetailRows":401,"totalDetailRows":402,
        "sort":sort,"requested":null,"basis":null});
    vis(&mut b)["rows"]
        .as_array_mut()
        .unwrap()
        .push(json!({"role":"detail","level":null,"cells":["other","3"]}));
    for field in ["shownDetailRows", "totalDetailRows"] {
        vis(&mut b)["window"][field] = json!(402);
    }
    if wrong_total {
        push_budget_row(&mut a, "grandTotal", Value::Null, "10000");
        push_budget_row(&mut b, "grandTotal", Value::Null, "2");
    }
    let order: Vec<SortKey> = serde_json::from_value(sort).unwrap();
    let capture = record(&a);
    let visual = &capture.pages()[0].visuals()[0];
    let candidate = candidate(&b, Some(2));
    assert_hold(
        &compare_visual(Some(visual), candidate.clone()),
        Reason::Windowed,
    );
    visual.prefix_diagnostic(&candidate, Some(&order))
}

fn assert_hold(result: &rfm_powerbi::comparison::VisualComparison, reason: Reason) {
    assert_eq!(
        (result.outcome, result.reasons.as_slice()),
        (Outcome::ProducedNotCompared, &[reason][..])
    );
}

pub(super) fn reduced(input: &mut Value, kind: &str) {
    vis(input)["window"] = json!({
        "mode":"unknown","offset":null,"shownDetailRows":null,"totalDetailRows":null,
        "sort":null,"requested":{"kind":kind,"count":null},"basis":null
    });
}

#[test]
fn independent_count_and_reduction() {
    for kind in ["Sample", "BinnedLineSample"] {
        let mut small = sample("i64", &[json!("1")]);
        reduced(&mut small, kind);
        let large = sample("i64", &[json!("1"), json!("2")]);
        for count in [None, Some(0), Some(3)] {
            assert_hold(&judge(&small, &large, count), Reason::CompletenessUndecided);
        }
        assert_hold(&judge(&small, &large, Some(2)), Reason::ReductionPossible);
        let full = judge(&small, &large, Some(1));
        assert_eq!(full.outcome, Outcome::ProducedValuesFailed);
        assert!(full.reasons.contains(&Reason::Mismatch(G1Class::RowCount)));
        assert_eq!(
            judge(&small, &sample("i64", &[json!("1")]), Some(1)).outcome,
            Outcome::ProducedValuesMatched
        );
        vis(&mut small)["rows"][0]["cells"][1] = json!("3");
        assert_hold(
            &judge(&small, &large, Some(2)),
            Reason::DiffersUnderReduction,
        );
        vis(&mut small)["rows"][0]["cells"][0] = json!("absent");
        assert_hold(
            &judge(&small, &large, Some(2)),
            Reason::DiffersUnderReduction,
        );
        let full = judge(&small, &large, Some(1));
        assert_eq!(full.outcome, Outcome::ProducedValuesFailed);
        assert!(
            full.reasons
                .contains(&Reason::Mismatch(G1Class::MissingGroups))
        );
    }
}

#[test]
fn count_is_unique_nonblank_detail_groups_not_rows() {
    let mut input = sample("i64", &[json!("1"), json!("1"), Value::Null]);
    let v = vis(&mut input);
    v["rows"][1]["cells"][0] = json!("k0");
    v["rows"]
        .as_array_mut()
        .unwrap()
        .push(json!({"role":"grandTotal","level":null,"cells":[null,"2"]}));
    assert_eq!(
        judge(&input, &input, Some(1)).outcome,
        Outcome::ProducedValuesMatched
    );
    assert_hold(
        &judge(&input, &input, Some(4)),
        Reason::CompletenessUndecided,
    );
}

#[test]
fn native_decimal_real_path_keeps_bands_duplicate_keys_and_second_measure() {
    let mut fixed = sample("decimal4", &[json!("10000"), json!("20000"), Value::Null]);
    let v = vis(&mut fixed);
    v["rows"][1]["cells"][0] = json!("k0");
    v["columns"].as_array_mut().unwrap().extend([
        json!({"id":"key2","type":"text","role":"key"}),
        json!({"id":"second","type":"i64","role":"measure"}),
    ]);
    v["grainKeys"] = json!(["key", "key2"]);
    for (row, second) in v["rows"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .zip(["3", "7", "4"])
    {
        row["cells"]
            .as_array_mut()
            .unwrap()
            .extend([json!("a"), json!(second)]);
    }
    v["rows"].as_array_mut().unwrap().extend([
        json!({"role":"subtotal","level":["key"],"cells":["k0","30000",null,"10"]}),
        json!({"role":"grandTotal","level":null,"cells":[null,"30000",null,"14"]}),
    ]);
    let mut reals = fixed.clone();
    let v = vis(&mut reals);
    v["columns"][1]["type"] = json!("f64");
    for (row, value) in v["rows"].as_array_mut().unwrap().iter_mut().zip([
        json!("1"),
        json!("2"),
        Value::Null,
        json!("3"),
        json!("3"),
    ]) {
        row["cells"][1] = value;
    }
    v["rows"].as_array_mut().unwrap().swap(0, 1);
    let result = judge(&fixed, &reals, None);
    assert_eq!(
        (result.outcome, result.reasons.as_slice(), result.trivial),
        (Outcome::ProducedValuesMatched, &[][..], false)
    );
    assert_eq!(
        (result.reference_rows, result.candidate_rows),
        (Some(5), Some(5))
    );
    assert_eq!(
        (result.measures["m"].compared, result.measures["m"].mixed),
        (5, 4)
    );
    assert_eq!(
        (
            result.measures["second"].compared,
            result.measures["second"].identical,
            result.measures["second"].mixed
        ),
        (5, 5, 0)
    );
    for (index, cell, replacement, reason) in [
        (0, 0, json!("absent"), G1Class::ExtraGroups),
        (2, 0, json!("absent"), G1Class::MissingGroups),
        (2, 1, json!("2"), G1Class::NullHandling),
        (3, 3, json!("99"), G1Class::MeasureValues),
        (4, 1, json!("3.2"), G1Class::MeasureValues),
    ] {
        let mut bad = reals.clone();
        vis(&mut bad)["rows"][index]["cells"][cell] = replacement;
        let result = judge(&fixed, &bad, None);
        assert_eq!(
            result.outcome,
            Outcome::ProducedValuesFailed,
            "{index}, {cell}"
        );
        assert!(
            result.reasons.contains(&Reason::Mismatch(reason)),
            "{:?}",
            result.reasons
        );
    }
    let a = sample("decimal4", &[Value::Null]);
    let b = sample("f64", &[Value::Null]);
    let result = judge(&a, &b, None);
    assert_eq!(
        (result.outcome, result.reasons.as_slice(), result.trivial),
        (Outcome::ProducedValuesMatched, &[][..], true)
    );
}

#[test]
fn statistics_keep_reduction_pairs_and_name_omitted_rows() {
    let mut a = sample("i64", &[json!("1"), json!("2")]);
    let b = sample("i64", &[json!("1"), json!("2"), json!("3")]);
    reduced(&mut a, "Sample");
    let result = judge(&a, &b, Some(3));
    assert_hold(&result, Reason::ReductionPossible);
    assert_eq!(result.measures["m"].compared, 2);
    let coverage = result.statistics_coverage.unwrap();
    assert_eq!(
        (
            coverage.paired,
            coverage.omitted_reference,
            coverage.omitted_candidate
        ),
        (2, 0, 1)
    );
    vis(&mut a)["rows"][0]["cells"][0] = json!("missing");
    let result = judge(&a, &b, Some(3));
    assert_hold(&result, Reason::DiffersUnderReduction);
    assert_eq!(result.measures["m"].compared, 1);
    let coverage = result.statistics_coverage.unwrap();
    assert_eq!(
        (
            coverage.paired,
            coverage.omitted_reference,
            coverage.omitted_candidate
        ),
        (1, 1, 2)
    );

    let a = sample("i64", &[json!("1"), json!("2")]);
    let b = sample("f64", &[json!("1.5"), json!("2")]);
    let result = judge(&a, &b, None);
    assert_eq!(result.measures["m"].compared, 2);
    assert_eq!(result.measures["m"].identical, 1);
    assert_eq!(result.reasons, [Reason::Mismatch(G1Class::CellType)]);
}

#[test]
fn projection_and_duplicate_rows() {
    let mut left = sample("text", &[json!("v"), json!("v")]);
    let v = vis(&mut left);
    let group = projection_id("Invented", "Bucket", Projection::Group);
    let aggregate = projection_id("Invented", "Bucket", Projection::Aggregate("COUNTA"));
    let other_aggregate = projection_id("Invented", "Bucket", Projection::Aggregate("SUM"));
    assert_ne!(aggregate, other_aggregate);
    assert_ne!(group, aggregate);
    v["columns"][0]["id"] = json!(group);
    v["columns"][1]["id"] = json!(aggregate);
    v["grainKeys"][0] = json!(group);
    v["rows"][1] = v["rows"][0].clone();
    let mut right = left.clone();
    let v = vis(&mut right);
    v["columns"].as_array_mut().unwrap().reverse();
    for row in v["rows"].as_array_mut().unwrap() {
        row["cells"].as_array_mut().unwrap().reverse();
    }
    assert_eq!(
        judge(&left, &right, None).outcome,
        Outcome::ProducedValuesMatched
    );
    vis(&mut right)["rows"][1]["cells"][1] = json!("other");
    let result = judge(&left, &right, None);
    assert_eq!(result.outcome, Outcome::ProducedValuesFailed);
    assert!(
        result
            .reasons
            .contains(&Reason::Mismatch(G1Class::ExtraGroups))
    );
    let mut right = left.clone();
    vis(&mut right)["rows"].as_array_mut().unwrap().pop();
    for key in ["shownDetailRows", "totalDetailRows"] {
        vis(&mut right)["window"][key] = json!(1);
    }
    assert!(
        judge(&left, &right, None)
            .reasons
            .contains(&Reason::Mismatch(G1Class::Multiplicity))
    );
}

#[test]
fn equal_row_counts_cannot_hide_a_duplicate_or_a_missing_total() {
    let mut a = sample("i64", &[json!("1"), json!("1"), json!("2")]);
    same_key(&mut a);
    let mut b = a.clone();
    vis(&mut b)["rows"][1]["cells"][1] = json!("2");
    let result = judge(&a, &b, None);
    assert_eq!(result.outcome, Outcome::ProducedValuesFailed);
    assert_eq!(result.reasons, [Reason::Mismatch(G1Class::Multiplicity)]);

    let b = a.clone();
    vis(&mut a)["rows"]
        .as_array_mut()
        .unwrap()
        .push(json!({"role":"grandTotal","level":null,"cells":[null,"4"]}));
    let result = judge(&a, &b, None);
    assert_eq!(result.outcome, Outcome::ProducedValuesFailed);
    assert!(
        result
            .reasons
            .contains(&Reason::Mismatch(G1Class::MissingGroups))
    );
}

fn same_key(input: &mut Value) {
    for row in vis(input)["rows"].as_array_mut().unwrap() {
        row["cells"][0] = json!("one");
    }
}

#[test]
fn non_greedy_measure_pairing() {
    let mut left = sample("decimal4", &[json!("0"), json!("0")]);
    vis(&mut left)["columns"].as_array_mut().unwrap().extend([
        json!({"id":"n","type":"f64","role":"measure"}),
        json!({"id":"p","type":"f64","role":"measure"}),
    ]);
    // The first row can use either partner. The second can only use the first.
    vis(&mut left)["rows"][0]["cells"]
        .as_array_mut()
        .unwrap()
        .extend([json!("0"), json!("0")]);
    vis(&mut left)["rows"][1]["cells"]
        .as_array_mut()
        .unwrap()
        .extend([json!("0.0000000001"), json!("-0.00000000075")]);
    let mut right = left.clone();
    vis(&mut right)["columns"][1]["type"] = json!("f64");
    vis(&mut right)["rows"][0]["cells"][2] = json!("0.0000000002");
    vis(&mut right)["rows"][0]["cells"][3] = json!("-0.00000000025");
    vis(&mut right)["rows"][1]["cells"][2] = json!("0.0000000003");
    vis(&mut right)["rows"][1]["cells"][3] = json!("0.00000000075");
    same_key(&mut left);
    same_key(&mut right);
    assert_eq!(
        judge(&left, &right, None).outcome,
        Outcome::ProducedValuesMatched
    );
    vis(&mut right)["rows"].as_array_mut().unwrap().reverse();
    assert_eq!(
        judge(&left, &right, None).outcome,
        Outcome::ProducedValuesMatched
    );
}

#[test]
fn bounded_duplicate_matching() {
    let mut a = sample("f64", &vec![json!("0"); 600]);
    let mut b = sample("f64", &vec![json!("0.0000000001"); 600]);
    same_key(&mut a);
    same_key(&mut b);
    assert_eq!(judge(&a, &b, None).outcome, Outcome::ProducedValuesMatched);
}

#[test]
fn negative_duplicate_rows_pair_without_search() {
    let mut a = sample(
        "decimal4",
        &(0..401)
            .map(|i| json!((10_000 * (i % 3 - 2)).to_string()))
            .collect::<Vec<_>>(),
    );
    let mut b = sample(
        "f64",
        &(0..401)
            .map(|i| json!((i % 3 - 2).to_string()))
            .collect::<Vec<_>>(),
    );
    same_key(&mut a);
    same_key(&mut b);
    assert_eq!(judge(&a, &b, None).outcome, Outcome::ProducedValuesMatched);
}

#[test]
fn reduced_schema_mismatch_is_a_failure_not_a_hold() {
    let mut left = sample("i64", &[json!("1")]);
    reduced(&mut left, "Sample");
    let mut right = sample("i64", &[json!("1"), json!("2")]);
    vis(&mut right)["columns"][1]["id"] = json!("unmapped");
    let result = judge(&left, &right, Some(2));
    assert_eq!(result.outcome, Outcome::ProducedValuesFailed);
    assert_eq!(result.reasons, [Reason::Mismatch(G1Class::ColumnMapping)]);
}

#[test]
fn wrong_exact_measure_is_not_a_group_or_normalization_failure() {
    for (ty, a, b) in [
        ("i64", "1", "2"),
        ("decimal4", "1", "2"),
        ("text", "One", "one"),
    ] {
        let result = judge(&sample(ty, &[json!(a)]), &sample(ty, &[json!(b)]), None);
        assert_eq!(result.outcome, Outcome::ProducedValuesFailed, "{ty}");
        assert_eq!(
            result.reasons,
            [Reason::Mismatch(G1Class::MeasureValues)],
            "{ty}"
        );
    }
}

#[test]
fn candidate_datetime_cannot_carry_a_zone() {
    use rfm_ir::gates::Cell;
    use rfm_powerbi::comparison::{Column, ColumnRole, NativeRow, NativeType, RowRole};
    let result = NativeTable::new(
        vec![Column {
            id: "m".into(),
            role: ColumnRole::Measure,
            ty: NativeType::DateTime,
        }],
        vec![NativeRow {
            role: RowRole::Detail,
            level: Default::default(),
            cells: vec![Cell::DateTime {
                date_time: "2026-01-01T00:00:00.25Z".to_owned(),
            }],
        }],
    );
    assert_eq!(result.unwrap_err(), Reason::UnsupportedType);
}

#[test]
fn native_type_matrix() {
    use G1Class::{CellType, ColumnMapping, MeasureValues, MissingGroups};
    for (ty, a, other, b, class) in [
        ("bool", json!(true), "bool", json!(true), None),
        ("text", json!("x"), "text", json!("X"), Some(MeasureValues)),
        (
            "i64",
            json!("9007199254740992"),
            "f64",
            json!("9007199254740992"),
            None,
        ),
        (
            "i64",
            json!("9007199254740993"),
            "f64",
            json!("9007199254740992"),
            Some(CellType),
        ),
        ("i64", json!("1"), "f64", json!("1.01"), Some(CellType)),
        (
            "date",
            json!("2026-01-01"),
            "dateTime",
            json!("2026-01-01T00:00:00"),
            None,
        ),
        (
            "date",
            json!("2026-01-01"),
            "dateTime",
            json!("2026-01-01T00:00:00.001"),
            Some(MeasureValues),
        ),
        (
            "dateTime",
            json!("2026-01-01T00:00:00"),
            "dateTime",
            json!("2026-01-01T00:00:00"),
            None,
        ),
        ("i64", json!("1"), "text", json!("1"), Some(ColumnMapping)),
    ] {
        let result = judge(&sample(ty, &[a]), &sample(other, &[b]), None);
        let outcome = if class.is_some() {
            Outcome::ProducedValuesFailed
        } else {
            Outcome::ProducedValuesMatched
        };
        assert_eq!(
            (result.outcome, result.reasons),
            (
                outcome,
                class.into_iter().map(Reason::Mismatch).collect::<Vec<_>>()
            ),
            "{ty}/{other}"
        );
    }
    for (ty, a, other, b, class) in [
        ("decimal4", json!("15000"), "f64", json!("1.5"), None),
        (
            "decimal4",
            json!("1000"),
            "f64",
            json!("0.1"),
            Some(CellType),
        ),
        (
            "f64",
            json!("1.5"),
            "f64",
            json!("1.5000000001"),
            Some(MissingGroups),
        ),
        ("f64", json!("1.5"), "f64", json!("1.5"), None),
        ("i64", json!("2"), "f64", json!("2"), None),
        (
            "date",
            json!("2026-01-01"),
            "dateTime",
            json!("2026-01-01T00:00:00"),
            None,
        ),
        (
            "text",
            json!("One"),
            "text",
            json!("one"),
            Some(MissingGroups),
        ),
        ("text", Value::Null, "text", json!(""), Some(MissingGroups)),
    ] {
        let mut left = sample("i64", &[json!("1")]);
        let mut right = left.clone();
        for (r, t, v) in [(&mut left, ty, a), (&mut right, other, b)] {
            vis(r)["columns"][0]["type"] = json!(t);
            vis(r)["rows"][0]["cells"][0] = v;
        }
        let result = judge(&left, &right, None);
        if let Some(class) = class {
            assert_eq!(
                result.outcome,
                Outcome::ProducedValuesFailed,
                "{ty}/{other}"
            );
            assert!(
                result.reasons.contains(&Reason::Mismatch(class)),
                "{ty}/{other}: {:?}",
                result.reasons
            );
        } else {
            assert_eq!(
                result.outcome,
                Outcome::ProducedValuesMatched,
                "{ty}/{other}"
            );
            assert!(result.reasons.is_empty(), "{ty}/{other}");
        }
    }
    let known = sample("i64", &[json!("1")]);
    for bad in [
        sample("future", &[json!("1")]),
        sample("i64", &[json!("01")]),
    ] {
        assert_hold(&judge(&bad, &known, None), Reason::UnsupportedType);
    }
}

#[test]
fn fixed_decimal_scale() {
    use rfm_powerbi::comparison::decimal4_units;
    assert_eq!(decimal4_units(123_400, 6), Some(1234));
    assert_eq!(decimal4_units(123_401, 6), None);
    assert_eq!(decimal4_units(-12, 2), Some(-1200));
    assert_eq!(decimal4_units(i128::MAX, 4), None);
}

#[test]
fn measure_tolerance_and_stats() {
    let left = sample(
        "decimal4",
        &[json!("10000"), json!("0"), json!("10000000000")],
    );
    let mut right = sample(
        "f64",
        &[json!("1"), json!("0.0000000005"), json!("1000000.0005")],
    );
    let result = judge(&left, &right, None);
    assert_eq!(result.outcome, Outcome::ProducedValuesMatched);
    assert!(!result.trivial);
    let m = &result.measures["m"];
    assert_eq!((m.identical, m.mixed), (1, 3));
    assert!((m.largest_difference.unwrap() - 0.0005).abs() < 1e-10);
    vis(&mut right)["rows"][1]["cells"][1] = json!("0.0000000011");
    let result = judge(&left, &right, None);
    assert_eq!(result.outcome, Outcome::ProducedValuesFailed);
    assert_eq!(result.reasons, [Reason::Mismatch(G1Class::MeasureValues)]);
}

#[test]
fn caller_supplies_typed_native_rows() {
    use rfm_ir::gates::Cell;
    use rfm_powerbi::comparison::{Column, ColumnRole, NativeRow, NativeType, RowRole};
    let columns = vec![
        Column {
            id: "m".into(),
            ty: NativeType::I64,
            role: ColumnRole::Measure,
        },
        Column {
            id: "key".into(),
            ty: NativeType::Text,
            role: ColumnRole::Key,
        },
    ];
    let row = NativeRow {
        role: RowRole::Detail,
        level: Default::default(),
        cells: vec![Cell::Integer(1), Cell::Text("k0".into())],
    };
    let capture = record(&sample("i64", &[json!("1")]));
    let table = NativeTable::new(columns.clone(), vec![row.clone()]).unwrap();
    assert_eq!(
        compare_visual(
            Some(&capture.pages()[0].visuals()[0]),
            Candidate::Complete {
                table,
                full_count: None
            }
        )
        .outcome,
        Outcome::ProducedValuesMatched,
    );
    let short = NativeRow {
        cells: vec![Cell::Integer(1)],
        ..row.clone()
    };
    assert_eq!(
        NativeTable::new(columns.clone(), vec![short]).unwrap_err(),
        Reason::Mismatch(G1Class::InvalidCandidate)
    );
    let wrong = NativeRow {
        cells: vec![Cell::Real(1.0), Cell::Text("k0".into())],
        ..row
    };
    assert_eq!(
        NativeTable::new(columns, vec![wrong]).unwrap_err(),
        Reason::UnsupportedType
    );
}

#[test]
fn null_and_evidence() {
    let left = sample("i64", &[Value::Null]);
    let result = judge(&left, &left, None);
    assert_eq!(result.outcome, Outcome::ProducedValuesMatched);
    assert!(result.trivial);
    assert_eq!(result.measures["m"].identical, 1);
    assert!(
        judge(&left, &sample("i64", &[json!("0")]), None)
            .reasons
            .contains(&Reason::Mismatch(G1Class::NullHandling))
    );
    let text = judge(
        &sample("text", &[Value::Null]),
        &sample("text", &[json!("")]),
        None,
    );
    assert_eq!(text.outcome, Outcome::ProducedValuesFailed);
    assert_eq!(text.reasons, [Reason::Mismatch(G1Class::NullHandling)]);
    let mut keys = left.clone();
    let v = vis(&mut keys);
    v["columns"].as_array_mut().unwrap().pop();
    v["rows"][0]["cells"].as_array_mut().unwrap().pop();
    assert_hold(&judge(&keys, &keys, None), Reason::NoCellCompared);
}

#[test]
fn total_bands() {
    let mut left = sample("i64", &[json!("1")]);
    let v = vis(&mut left);
    v["columns"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id":"key2","type":"text","role":"key"}));
    v["grainKeys"].as_array_mut().unwrap().push(json!("key2"));
    v["rows"][0]["cells"]
        .as_array_mut()
        .unwrap()
        .push(json!("other"));
    v["rows"].as_array_mut().unwrap().extend([
        json!({"role":"subtotal","level":["key"],"cells":[null,"2",null]}),
        json!({"role":"grandTotal","level":null,"cells":[null,"2",null]}),
    ]);
    let mut right = left.clone();
    vis(&mut right)["rows"].as_array_mut().unwrap().reverse();
    assert_eq!(
        judge(&left, &right, None).outcome,
        Outcome::ProducedValuesMatched
    );
    vis(&mut right)["rows"][1]["level"] = json!(["key2"]);
    let result = judge(&left, &right, None);
    assert_eq!(result.outcome, Outcome::ProducedValuesFailed);
    assert!(
        result
            .reasons
            .contains(&Reason::Mismatch(G1Class::MissingGroups))
    );
}

#[test]
fn hidden_window_and_diagnostic() {
    let mut left = sample("i64", &[json!("1")]);
    let right = sample("i64", &[json!("1"), json!("2")]);
    vis(&mut left)["window"] = json!({"mode":"unknown","offset":0,"shownDetailRows":1,"totalDetailRows":2,
        "sort":[{"columnId":"key","direction":"asc"}],"requested":null,"basis":null});
    let state = &mut left["pages"][0]["state"];
    state["sort"]["value"] =
        json!([{"visualId":"visual","keys":[{"columnId":"key","direction":"asc"}]}]);
    left["pages"][0]["stateKey"] = json!(signed(&left["pages"][0]["state"]));
    assert_eq!(judge(&left, &right, Some(2)).reasons, [Reason::Windowed]);
    vis(&mut left)["window"]["mode"] = json!("complete");
    vis(&mut left)["window"]["basis"] = json!("noReduction");
    assert_eq!(judge(&left, &right, Some(2)).reasons, [Reason::Windowed]);
    vis(&mut left)["window"]["mode"] = json!("prefix");
    vis(&mut left)["window"]["basis"] = Value::Null;
    let order: Vec<SortKey> =
        serde_json::from_value(vis(&mut left)["window"]["sort"].clone()).unwrap();
    let check = |a: &Value, b: &Value, order: Option<&[SortKey]>| {
        let capture = record(a);
        let visual = &capture.pages()[0].visuals()[0];
        let candidate = candidate(b, Some(2));
        assert_eq!(
            compare_visual(Some(visual), candidate.clone()).outcome,
            Outcome::ProducedNotCompared
        );
        visual.prefix_diagnostic(&candidate, order)
    };
    assert_eq!(check(&left, &right, Some(&order)), WindowCheck::Matched);
    assert_eq!(check(&left, &right, None), WindowCheck::NotCompared);
    let mut reversed_order = order.clone();
    reversed_order[0].direction = rfm_powerbi::comparison::Direction::Desc;
    assert_eq!(
        check(&left, &right, Some(&reversed_order)),
        WindowCheck::NotCompared
    );
    let capture = record(&left);
    let visual = &capture.pages()[0].visuals()[0];
    assert_eq!(
        visual.prefix_diagnostic(&candidate(&right, Some(99)), Some(&order)),
        WindowCheck::NotCompared
    );
    let larger = sample("i64", &[json!("1"), json!("2"), json!("3")]);
    assert_eq!(
        visual.prefix_diagnostic(&candidate(&larger, Some(3)), Some(&order)),
        WindowCheck::NotCompared
    );
    let mut tied = right.clone();
    vis(&mut tied)["rows"][1]["cells"][0] = json!("k0");
    assert_eq!(
        visual.prefix_diagnostic(&candidate(&tied, Some(1)), Some(&order)),
        WindowCheck::NotCompared
    );
    let mut wrong = right.clone();
    vis(&mut wrong)["rows"][0]["cells"][1] = json!("3");
    assert_eq!(check(&left, &wrong, Some(&order)), WindowCheck::Mismatched);
    vis(&mut wrong)["rows"]
        .as_array_mut()
        .unwrap()
        .push(json!({"role":"grandTotal","level":null,"cells":[null,"3"]}));
    assert_eq!(check(&left, &wrong, Some(&order)), WindowCheck::NotCompared);
    let mut total_left = left.clone();
    let mut total_right = right;
    for (input, total) in [(&mut total_left, "3"), (&mut total_right, "4")] {
        vis(input)["rows"]
            .as_array_mut()
            .unwrap()
            .push(json!({"role":"grandTotal","level":null,"cells":[null,total]}));
    }
    assert_eq!(
        check(&total_left, &total_right, Some(&order)),
        WindowCheck::Mismatched
    );
}

#[test]
fn first_n_cannot_certify_a_tolerance_tie_or_wrong_numeric_order() {
    let mut a = sample("f64", &[json!("1")]);
    let sort = json!([{"columnId":"m","direction":"asc"}]);
    a["pages"][0]["state"]["sort"]["value"] = json!([{"visualId":"visual","keys":sort}]);
    a["pages"][0]["stateKey"] = json!(signed(&a["pages"][0]["state"]));
    vis(&mut a)["window"] = json!({"mode":"prefix","offset":0,"shownDetailRows":1,"totalDetailRows":2,
        "sort":sort,"requested":null,"basis":null});
    let keys: Vec<SortKey> = serde_json::from_value(sort).unwrap();
    let capture = record(&a);
    let visual = &capture.pages()[0].visuals()[0];
    for b in [
        sample("f64", &[json!("1.0000000005"), json!("1.0000000009")]),
        sample("f64", &[json!("2"), json!("1")]),
    ] {
        assert_eq!(
            visual.prefix_diagnostic(&candidate(&b, Some(2)), Some(&keys)),
            WindowCheck::NotCompared
        );
    }
}

#[test]
fn first_n_cut_uses_the_leading_difference_and_both_measure_types() {
    for (ty, values, later_key) in [
        ("f64", ["1000000", "1000000.0001"], true),
        ("decimal4", ["10000000000", "10000000001"], false),
    ] {
        let mut a = sample("f64", &[json!("1000000")]);
        let mut b = sample(ty, &values.map(|value| json!(value)));
        let mut sort = vec![json!({"columnId":"m","direction":"asc"})];
        if later_key {
            sort.push(json!({"columnId":"key","direction":"asc"}));
        } else {
            vis(&mut b)["rows"][1]["cells"][0] = json!("k0");
        }
        vis(&mut a)["rows"][0]["cells"][0] = json!("different");
        a["pages"][0]["state"]["sort"]["value"] = json!([{"visualId":"visual","keys":sort}]);
        a["pages"][0]["stateKey"] = json!(signed(&a["pages"][0]["state"]));
        vis(&mut a)["window"] = json!({"mode":"prefix","offset":0,"shownDetailRows":1,"totalDetailRows":2,
            "sort":sort,"requested":null,"basis":null});
        let keys: Vec<SortKey> = serde_json::from_value(json!(sort)).unwrap();
        let capture = record(&a);
        assert_eq!(
            capture.pages()[0].visuals()[0].prefix_diagnostic(&candidate(&b, None), Some(&keys)),
            WindowCheck::NotCompared,
            "{ty}"
        );
    }
}

#[test]
fn holds_and_query_refusals() {
    let good = sample("i64", &[json!("1")]);
    assert_hold(
        &compare_visual(None, candidate(&good, None)),
        Reason::NoRecord,
    );
    assert_hold(
        &compare_visual(None, Candidate::Held(Reason::QueryNotRun)),
        Reason::NoRecord,
    );
    let mut hidden = good.clone();
    reduced(&mut hidden, "Sample");
    vis(&mut hidden)["status"] = json!("windowed");
    vis(&mut hidden)["reason"] = json!("windowed");
    assert_hold(&judge(&hidden, &good, Some(1)), Reason::Windowed);
    let hold = record(&hidden);
    let held = &hold.pages()[0].visuals()[0];
    for reason in [
        Reason::ClockDependent,
        Reason::RevisionMismatch,
        Reason::UnpublishedRevision,
    ] {
        assert_hold(&compare_visual(Some(held), Candidate::Held(reason)), reason);
    }
    assert_hold(
        &compare_visual(Some(held), Candidate::Held(Reason::QueryNotRun)),
        Reason::Windowed,
    );
    hidden["pages"][0]["state"]["mode"]["value"] = json!("other");
    hidden["pages"][0]["stateKey"] = json!(signed(&hidden["pages"][0]["state"]));
    assert_hold(&judge(&hidden, &good, None), Reason::UnsupportedState);
    let inputs = record(&good);
    let visual = &inputs.pages()[0].visuals()[0];
    let invalid = compare_visual(Some(visual), Candidate::Failed(Reason::QueryNotRun));
    assert_eq!(invalid.outcome, Outcome::ProducedValuesFailed);
    assert_eq!(
        invalid.reasons,
        [Reason::Mismatch(G1Class::InvalidCandidate)]
    );
    for code in [
        Reason::AppQueryRefused,
        Reason::QueryTimedOut,
        Reason::QueryMemoryLimit,
    ] {
        for row in [None, Some(held)] {
            let result = compare_visual(row, Candidate::Failed(code));
            assert_eq!(result.outcome, Outcome::ProducedValuesFailed);
            assert_eq!(result.reasons, [code]);
        }
    }
    for (name, reason) in [
        ("captureFailed", Reason::CaptureFailed),
        ("ambiguousResult", Reason::AmbiguousResult),
        ("unbound", Reason::Unbound),
        ("unsupportedType", Reason::UnsupportedType),
        ("unsupportedState", Reason::UnsupportedState),
        ("unknownShape", Reason::UnknownShape),
    ] {
        let mut bad = good.clone();
        let v = vis(&mut bad);
        v["status"] = json!(if reason == Reason::UnknownShape {
            "unknownShape"
        } else {
            "failed"
        });
        v["reason"] = json!(name);
        v["rows"] = json!([]);
        v["window"] = Value::Null;
        v["provenance"]["binding"] = json!("none");
        v["provenance"]["observedAt"] = Value::Null;
        assert_hold(&judge(&bad, &good, None), reason);
        assert_hold(
            &compare_visual(
                Some(&record(&bad).pages()[0].visuals()[0]),
                Candidate::Held(Reason::QueryNotRun),
            ),
            reason,
        );
    }
    let mut prefix = good.clone();
    vis(&mut prefix)["window"]["mode"] = json!("prefix");
    vis(&mut prefix)["window"]["basis"] = Value::Null;
    vis(&mut prefix)["window"]["totalDetailRows"] = Value::Null;
    assert_hold(&judge(&prefix, &good, Some(1)), Reason::Windowed);
}
