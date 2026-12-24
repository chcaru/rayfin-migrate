use rfm_fabric::{
    arrow::{ArrowField, ArrowTable},
    dax::DaxType,
};

use super::*;

const ID: &str = "12345678-9ABC-4DEF-8123-456789ABCDEF";

fn time(s: &str) -> Timestamp {
    format!("2031-02-03T04:05:{s}Z").parse().unwrap()
}

fn entry(start: &str, status: &str, end: Option<&str>) -> RefreshEntry {
    RefreshEntry {
        request_id: Guid::parse(ID).unwrap(),
        status: status.into(),
        start: time(start),
        end: end.map(time),
    }
}

#[test]
fn history_needs_a_unique_finished_newest_success() {
    let success = || entry("20", "Completed", Some("30"));
    let history = newest(vec![success(), entry("00", "Failed", Some("10"))]).unwrap();
    assert_eq!((history.1, history.2), (time("20"), time("30")));
    assert!(newest(vec![entry("00", "Cancelled", None), success()]).is_some());
    assert!(newest(vec![entry("00", "Other", Some("10")), success()]).is_some());
    assert!(newest(vec![entry("00", "Unknown", None), success()]).is_none());
    for bad in [
        entry("20", "Completed", Some("40")),
        entry("40", "Failed", Some("50")),
        entry("40", "Unknown", None),
        entry("00", "Cancelled", Some("31")),
        entry("10", "Completed", Some("00")),
    ] {
        assert!(newest(vec![success(), bad]).is_none());
    }
}

#[rustfmt::skip]
fn row(r: &str, marker: DaxValue) -> BoundedTable {
    let names = ["[r]", "[m]", "[s]", "[v]"];
    BoundedTable {
        table: ArrowTable {
            fields: names.into_iter().zip([DaxType::DateTime, DaxType::DateTime, DaxType::DateTime, DaxType::String])
                .map(|(name, data_type)| ArrowField { name: name.into(), data_type }).collect(),
            rows: vec![vec![
                DaxValue::DateTime(format!("2031-02-03T04:05:{r}")),
                DaxValue::DateTime("2031-02-03T03:04:05.007".into()),
                DaxValue::DateTime("2031-02-03T03:04:05.125".into()),
                marker,
            ]],
            complete: true,
        },
        date32_columns: vec![false; 4],
    }
}

#[test]
#[rustfmt::skip]
fn epoch_checks_shape_cells_and_inclusive_window() {
    let r = newest(vec![entry("20", "Completed", Some("30"))]).unwrap();
    for (time, valid) in [("09.999",false), ("10",true), ("40",true), ("40.001",false),
        ("20.0001",false), ("20Z",false)] {
        assert_eq!(epoch(&r, row(time, DaxValue::Blank)).is_some(), valid, "{time}");
    }
    for col in 0..3 {
        for bad in [DaxValue::Blank, DaxValue::String("not a time".into())] {
            let mut answer = row("20", DaxValue::Blank);
            answer.table.rows[0][col] = bad;
            assert!(epoch(&r, answer).is_none());
        }
    }
    for v in [DaxValue::String("-".into()), DaxValue::String(" ".into()),
        DaxValue::Int64(0), DaxValue::String("x".repeat(513)), DaxValue::String("a\nb".into())] {
        assert!(epoch(&r, row("20", v)).is_none());
    }
    let mut answer = row("20", DaxValue::Blank);
    answer.table.rows.push(answer.table.rows[0].clone());
    assert!(epoch(&r, answer).is_none());
    let mut answer = row("20", DaxValue::Blank);
    answer.date32_columns[1] = true;
    assert!(epoch(&r, answer).is_none());
    let mut answer = row("20", DaxValue::Blank);
    answer.table.fields[3].name = "[x]".into();
    assert!(epoch(&r, answer).is_none());
    let mut answer = row("20", DaxValue::Blank);
    answer.table.fields.push(answer.table.fields[3].clone());
    assert!(epoch(&r, answer).is_none());
}
