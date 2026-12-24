use super::*;
use crate::comparison::{Capture, Direction, NativeRow, NativeTable, State};
use serde_json::{Value, json};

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
