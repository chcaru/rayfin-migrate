use super::{judge, sample, values::reduced, vis};
use rfm_ir::gates::{G1Class, ReportVisualOutcome as Outcome, ReportVisualReason as Reason};
use serde_json::{Value, json};

#[test]
fn count_challenges_a_complete_claim_in_both_directions() {
    let captured = sample("i64", &[json!("1"), json!("2"), json!("3")]);
    let larger = sample(
        "i64",
        &[json!("1"), json!("2"), json!("3"), json!("4"), json!("5")],
    );
    let reasons = [(&captured, 2), (&captured, 5), (&larger, 5)]
        .map(|(app, count)| judge(&captured, app, Some(count)).reasons);
    assert_eq!(reasons, [[Reason::CompletenessUndecided]; 3]);
}

#[test]
fn empty_sampled_chart_uses_the_count_not_no_data() {
    let mut capture = sample("i64", &[]);
    reduced(&mut capture, "Sample");
    let full = sample("i64", &[json!("1")]);
    assert_eq!(
        judge(&capture, &full, Some(1)).reasons,
        [Reason::ReductionPossible]
    );
    assert_eq!(
        judge(&capture, &capture, Some(0)).reasons,
        [Reason::BothTablesEmpty]
    );
    assert_eq!(
        judge(&capture, &capture, None).reasons,
        [Reason::CompletenessUndecided]
    );
}

#[test]
fn singleton_groups_do_not_spend_duplicate_search_budget() {
    let table = |ty, atom: Value| {
        let mut table = sample(ty, &vec![atom.clone(); 18_000]);
        let v = vis(&mut table);
        for i in 1..8 {
            v["columns"]
                .as_array_mut()
                .unwrap()
                .push(json!({"id":format!("m{i}"),"type":ty,"role":"measure"}));
        }
        for row in v["rows"].as_array_mut().unwrap() {
            row["cells"]
                .as_array_mut()
                .unwrap()
                .extend(std::iter::repeat_n(atom.clone(), 7));
        }
        table
    };
    for (ty, value) in [("f64", json!("1")), ("decimal4", json!("10000"))] {
        let result = judge(
            &table(ty, value),
            &table("f64", json!("1.0000000005")),
            None,
        );
        assert_eq!(result.outcome, Outcome::ProducedValuesMatched, "{ty}");
        assert_eq!(result.measures["m"].compared, 18_000);
        assert_eq!(
            result.measures["m"].mixed,
            if ty == "f64" { 0 } else { 18_000 }
        );
    }
}

#[test]
fn unequal_decimals_are_not_rounded_into_a_match() {
    let a = sample("decimal4", &[json!("9007199254740992")]);
    let b = sample("decimal4", &[json!("9007199254740993")]);
    let result = judge(&a, &b, None);
    assert_eq!(result.outcome, Outcome::ProducedValuesFailed);
    assert_eq!(result.reasons, [Reason::Mismatch(G1Class::MeasureValues)]);
    assert_eq!(result.measures["m"].largest_difference, Some(0.0001));
}

#[test]
fn wrong_total_and_blank_detail_do_not_stand_in_for_a_total() {
    let mut a = sample("i64", &[json!("1"), json!("2")]);
    vis(&mut a)["rows"][1]["cells"][0] = Value::Null;
    let totals = vis(&mut a)["rows"].as_array_mut().unwrap();
    totals.push(json!({"role":"grandTotal","level":null,"cells":[null,"3"]}));
    let mut app = a.clone();
    vis(&mut app)["rows"][2]["cells"][1] = json!("2");
    let result = judge(&a, &app, None);
    assert_eq!(result.outcome, Outcome::ProducedValuesFailed);
    assert_eq!(result.reasons, [Reason::Mismatch(G1Class::MeasureValues)]);
    vis(&mut app)["rows"][2]["cells"][1] = json!("3");
    vis(&mut app)["rows"][2]["role"] = json!("detail");
    for field in ["shownDetailRows", "totalDetailRows"] {
        vis(&mut app)["window"][field] = json!(3);
    }
    let result = judge(&a, &app, None);
    assert_eq!(result.outcome, Outcome::ProducedValuesFailed);
    assert!(
        result
            .reasons
            .contains(&Reason::Mismatch(G1Class::MissingGroups))
    );
}

#[test]
fn omitted_row_is_not_null_padding() {
    let a = sample("i64", &[json!("1"), Value::Null]);
    let app = sample("i64", &[json!("1")]);
    assert!(
        judge(&a, &app, None)
            .reasons
            .contains(&Reason::Mismatch(G1Class::RowCount))
    );
    assert_eq!(judge(&a, &a, None).outcome, Outcome::ProducedValuesMatched);
}

#[test]
fn positive_offset_is_windowed_even_without_known_total() {
    let mut a = sample("i64", &[json!("1")]);
    let b = a.clone();
    reduced(&mut a, "Sample");
    vis(&mut a)["window"]["offset"] = json!(2);
    assert_eq!(judge(&a, &b, Some(1)).reasons, [Reason::Windowed]);
}
