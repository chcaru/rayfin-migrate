use super::*;
use crate::comparison::{Capture, Direction, NativeRow, NativeTable, State};
use serde_json::{Value, json};

#[test]
fn pilot_count_refuses_nontext_filters_and_reserved_group_names() {
    let b = crate::budget::Budget::new(crate::Limits::default());
    let text = |s| b.text(s).unwrap();
    let mut binding = VisualBinding {
        page: text("page"),
        visual: text("visual"),
        visual_type: text("barChart"),
        sheet: "sheet:example".parse().unwrap(),
        query: "toy".into(),
        columns: [("group", "Bucket"), ("measure", "Amount")]
            .map(|(role, field)| ColumnBinding {
                role,
                field: field.into(),
                table: "Toy".into(),
                result_column: format!("[{field}]"),
                aggregate: None,
            })
            .into(),
    };
    for (field, ty) in [
        ("Bucket", "text"),
        ("Bucket", "i64"),
        ("GroupCount", "text"),
    ] {
        binding.columns[0].field = field.into();
        let filters = serde_json::from_value(json!([{
            "scope":"page","ownerId":"page","op":"in","type":ty,"values":["1"],
            "fieldId":json!(["group","Toy",field,null]).to_string()
        }]))
        .unwrap();
        let plan = CountPlan {
            binding: &binding,
            filters,
        };
        assert!(plan.render_count().unwrap().is_some(), "{field} {ty}");
        assert_eq!(
            plan.render_pilot_count().is_ok(),
            field == "Bucket" && ty == "text",
            "{field} {ty}"
        );
    }
}

#[test]
fn count_cannot_be_a_total_band() {
    assert_eq!(
        scalar(TypedResult {
            columns: vec![ResultColumn {
                name: "[GroupCount]".into(),
                ty: NativeType::I64,
            }],
            rows: vec![ResultRow {
                band: Band::GrandTotal,
                cells: vec![Atom::Integer(3)],
            }],
        }),
        None
    );
}

#[test]
#[rustfmt::skip]
fn pilot_count_checks_dates_in_both_roles_and_needs_the_projection() {
    let doc: Value = serde_json::from_slice(include_bytes!(
        "../../../../tests/fixtures/invented_comparison/capture.json"
    )).unwrap();
    let page = &doc["pages"][0];
    let visual = &page["visuals"][1];
    let b = crate::budget::Budget::new(crate::Limits::default());
    let text = |value: &Value| b.text(value.as_str().unwrap()).unwrap();
    let binding = VisualBinding {
        page: text(&page["pageId"]), visual: text(&visual["sdkVisualId"]), visual_type: text(&visual["kind"]),
        sheet: "sheet:example".parse().unwrap(), query: "toy".into(),
        columns: [("group", "Bucket", "[group0]"), ("measure", "Amount Total", "[value0]")]
            .map(|(role, field, name)| ColumnBinding {
                role, field: field.into(), table: "Invented".into(), result_column: name.into(), aggregate: None,
            }).into(),
    };
    let plan = CountPlan { binding: &binding, filters: vec![] };
    for slot in 0..2 {
        for (reference, result, matches) in [
            ("date", NativeType::DateTime, false), ("dateTime", NativeType::Date, false),
            ("date", NativeType::Date, true),
        ] {
            let mut observed = doc.clone();
            let visual = &mut observed["pages"][0]["visuals"][1];
            visual["columns"][slot]["type"] = json!(reference);
            for (i, row) in visual["rows"].as_array_mut().unwrap().iter_mut().enumerate() {
                let suffix = if reference == "dateTime" { "T00:00:00" } else { "" };
                row["cells"][slot] = json!(format!("2026-01-0{}{suffix}", i + 1));
            }

            let capture = Capture::parse(&serde_json::to_vec(&observed).unwrap()).unwrap();
            let mut columns = binding.columns.iter().zip([NativeType::I64, NativeType::F64])
                .map(|(col, ty)| ResultColumn { name: col.result_column.clone(), ty }).collect::<Vec<_>>();
            columns[slot].ty = result;
            assert_eq!(plan.pilot_dates_match(&capture, &columns), matches, "{slot} {reference} {result:?}");
            columns.remove(slot);
            assert!(!plan.pilot_dates_match(&capture, &columns), "missing slot {slot}");
        }
    }
}

#[test]
#[rustfmt::skip]
fn count_plan_omits_sort_keys_and_keeps_both_measures() {
    let b = crate::budget::Budget::new(crate::Limits::default());
    let text = |s| b.text(s).unwrap();
    let mut binding = VisualBinding {
        page: text("page"), visual: text("visual"), visual_type: text("barChart"),
        sheet: "sheet:example".parse().unwrap(), query: "toy".into(),
        columns: [("group", "Color", None), ("group", "Bucket", None), ("sort", "Rank", None),
            ("measure", "First", None), ("aggregate", "Second", Some("MAX"))]
            .map(|(role, field, aggregate)| ColumnBinding {
                role, field: field.into(), table: "Data".into(), result_column: format!("[{field}]"), aggregate,
            }).into(),
    };
    let dax = CountPlan { binding: &binding, filters: vec![] }.render_pilot_count().unwrap().unwrap();
    assert!(!dax.contains("Rank"), "sort-only key is not part of the detail grain");
    assert!(dax.contains("SUMMARIZECOLUMNS('Data'[Color], 'Data'[Bucket], \"@rfmCount0\", 'Data'[First], \"@rfmCount1\", MAX('Data'[Second]))"));
    assert!(dax.contains("NOT ISBLANK([@rfmCount0]) || NOT ISBLANK([@rfmCount1])"));
    binding.columns.retain(|b| b.role != "group");
    assert_eq!(CountPlan { binding: &binding, filters: vec![] }.render_pilot_count().unwrap(), None);
}

#[test]
fn window_cut_must_be_stable_even_before_the_tiebreaker() {
    let mut doc: Value = serde_json::from_slice(include_bytes!(
        "../../../../tests/fixtures/invented_comparison/capture.json"
    ))
    .unwrap();
    let page = &mut doc["pages"][0];
    let raw = &page["visuals"][1];
    let id = raw["sdkVisualId"].clone();
    let key_id = raw["columns"][0]["id"].as_str().unwrap().to_owned();
    let measure = raw["columns"][1]["id"].as_str().unwrap().to_owned();
    let sort =
        json!([{"columnId":measure,"direction":"asc"},{"columnId":key_id,"direction":"asc"}]);
    page["state"]["sort"]["value"]
        .as_array_mut()
        .unwrap()
        .push(json!({"visualId":id,"keys":sort}));
    let state: State = serde_json::from_value(page["state"].clone()).unwrap();
    page["stateKey"] = json!(state.key().unwrap());
    let raw = &mut page["visuals"][1];
    raw["rows"].as_array_mut().unwrap().truncate(1);
    raw["status"] = json!("windowed");
    raw["reason"] = json!("windowed");
    raw["window"] = json!({"mode":"prefix","offset":0,"shownDetailRows":1,
        "totalDetailRows":2,"sort":sort,"requested":null,"basis":null});
    let capture = Capture::parse(&serde_json::to_vec(&doc).unwrap()).unwrap();
    let visual = &capture.pages()[0].visuals()[1];
    let order = [
        SortKey {
            column_id: measure,
            direction: Direction::Asc,
        },
        SortKey {
            column_id: key_id,
            direction: Direction::Asc,
        },
    ];
    let start = 1730.991;
    let check = |next| {
        let rows = [start, next]
            .into_iter()
            .enumerate()
            .map(|(i, n)| NativeRow {
                role: RowRole::Detail,
                level: Default::default(),
                cells: vec![Cell::Integer(i as i64), Cell::Real(n)],
            })
            .collect();
        let table = NativeTable::new(visual.record.columns.clone(), rows).unwrap();
        diagnose_window(visual, &ProjectedTable(table), &order, 2)
    };
    assert_eq!(check(start + 1.), WindowCheck::Matched);
    assert_eq!(check(start), WindowCheck::NotCompared);
    assert_eq!(check(start + 1e-8), WindowCheck::NotCompared);
}
