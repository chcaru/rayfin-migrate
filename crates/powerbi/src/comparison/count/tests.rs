use super::*;
use serde_json::json;

fn filter(scope: &str, owner: &str, field: &str, ty: &str, values: Value) -> Filter {
    serde_json::from_value(json!({
        "scope": scope, "ownerId": owner, "op": "in", "type": ty, "values": values,
        "fieldId": projection_id("Data", field, Projection::Group),
    }))
    .unwrap()
}

#[test]
fn count_is_distinct_display_grain_under_all_scoped_predicates() {
    let dax = render(
        "page",
        "visual",
        [("Data", "Color"), ("Data", "Bucket"), ("Data", "Color")].into_iter(),
        [("Data", "First", None), ("Data", "Second", Some("MAX"))].into_iter(),
        &[
            filter("report", "report", "Color", "text", json!(["a", "b"])),
            filter("page", "page", "Color", "text", json!(["b", "c"])),
            filter("visual", "visual", "Bucket", "i64", json!(["0", "1", "2"])),
        ],
    )
    .unwrap();
    assert_eq!(
        dax,
        r#"EVALUATE ROW("GroupCount", CONVERT(COALESCE(COUNTROWS(FILTER(SUMMARIZECOLUMNS('Data'[Color], 'Data'[Bucket],
FILTER(ALL('Data'[Color]), ('Data'[Color] IN { "a", "b" }) && ('Data'[Color] IN { "b", "c" })),
FILTER(ALL('Data'[Bucket]), ('Data'[Bucket] IN { 0, 1, 2 })), "@rfmCount0", 'Data'[First], "@rfmCount1", MAX('Data'[Second])),
NOT ISBLANK([@rfmCount0]) || NOT ISBLANK([@rfmCount1]))), 0), INTEGER))
"#
    );
    // Independent worked oracle, not DAX execution.
    let input = [
        ('a', 0, Some(9), Some(9)),
        ('b', 3, Some(9), Some(9)),
        ('b', 0, None, None),
        ('b', 1, None, Some(7)),
        ('b', 1, None, Some(7)),
        ('b', 2, Some(0), None),
    ];
    let observed = |buckets: &[i32]| {
        input
            .iter()
            .filter(|(color, bucket, a, b)| {
                *color == 'b' && buckets.contains(bucket) && (a.is_some() || b.is_some())
            })
            .map(|&(color, bucket, ..)| (color, bucket))
            .collect::<std::collections::BTreeSet<_>>()
    };
    assert_eq!(observed(&[0, 1, 2]), [('b', 1), ('b', 2)].into());
    assert_eq!(observed(&[0]).len(), 0);
}

#[test]
fn quoted_tokens_and_native_members() {
    assert_eq!(
        field_token("Ta'ble\n", "a]b\"c\n").unwrap(),
        "'Ta''ble\n'[a]]b\"c\n]"
    );
    #[rustfmt::skip]
    let tokens = [
        (NativeType::Text, json!("4\"\n"), "\"4\"\"\n\""),
        (NativeType::Text, json!("4"), "\"4\""),
        (NativeType::I64, json!("4"), "4"),
        (NativeType::I64, json!("-9223372036854775808"), "(-9223372036854775807 - 1)"),
        (NativeType::F64, json!("4.25"), "4.25e0"),
        (NativeType::Decimal4, json!("9007199254740993001"), "(CURRENCY(900719925474099) + CURRENCY(0.3001))"),
        (NativeType::Bool, json!(false), "FALSE()"),
        (NativeType::DateTime, json!("2026-01-02T03:04:05"), "dt\"2026-01-02T03:04:05\""),
        (NativeType::I64, Value::Null, "BLANK()"),
    ];
    for (ty, value, expected) in tokens {
        let mut token = String::new();
        literal(&mut token, ty, &value).unwrap();
        assert_eq!(token, expected);
    }
    for (value, currency) in [
        ("-3001", "(CURRENCY(0) + CURRENCY(-0.3001))"),
        ("-10001", "(CURRENCY(-1) + CURRENCY(-0.0001))"),
        ("10001", "(CURRENCY(1) + CURRENCY(0.0001))"),
    ] {
        let dax = render(
            "page",
            "visual",
            [("Data", "Color")].into_iter(),
            [("Data", "First", None)].into_iter(),
            &[filter("page", "page", "Price", "decimal4", json!([value]))],
        )
        .unwrap();
        assert!(
            dax.contains(&format!("('Data'[Price] IN {{ {currency} }})")),
            "{dax}"
        );
    }
}

#[test]
fn refuse_uncertified_or_lossy_members() {
    let allowed = || filter("visual", "visual", "Color", "text", json!(["a"]));
    #[rustfmt::skip]
    let filters = [
        Filter { owner_id: "sibling".into(), ..allowed() },
        filter("page", "other", "Color", "text", json!(["a"])),
        Filter { op: "notIn".into(), ..allowed() },
        Filter { field_id: r#"["measure","Data","Color",null]"#.into(), ..allowed() },
        Filter { ty: "unknown".into(), ..allowed() },
        Filter { values: vec![json!("a"), Value::Null], ..allowed() },
        Filter { values: vec![json!(1)], ..allowed() },
        filter("visual", "visual", "Color", "text", json!(["a\0b"])),
        filter("visual", "visual", "Date", "dateTime", json!(["2026-01-02T03:04:05.001"])),
        filter("visual", "visual", "Date", "dateTime", json!(["1900-02-28T23:59:59"])),
    ];
    for f in filters {
        let groups = [("Data", "Color")].into_iter();
        let measures = [("Data", "First", None)].into_iter();
        assert_eq!(
            render("page", "visual", groups, measures, &[f]),
            Err(NotRepresentable)
        );
    }

    assert!(matches!(
        field_token("Bad\0", "Name"),
        Err(NotRepresentable)
    ));
}

#[test]
fn refuse_uncertified_grain_aggregates_and_filters() {
    let check = |field, measures: &[(&str, &str, Option<&str>)], filters: &[Filter]| {
        let groups = [("Data", field)].into_iter();
        let measures = measures.iter().copied();
        assert_eq!(
            render("page", "visual", groups, measures, filters),
            Err(NotRepresentable),
            "{field:?} {filters:?}"
        );
    };
    let measures = [("Data", "First", None)];
    for field in ["", "a\0b", "@rfmCount0"] {
        check(field, &measures, &[]);
    }
    check("Color", &[], &[]);
    check("Color", &[("Data", "First", Some("UNKNOWN"))], &[]);
    let f = |scope, owner, ty, values| filter(scope, owner, "Color", ty, values);
    for (scope, owner, ty, values) in [
        ("report", "", "text", json!(["a"])),
        ("other", "visual", "text", json!(["a"])),
        ("page", "page", "text", json!([])),
        ("page", "page", "date", json!(["2026-01-02"])),
        (
            "page",
            "page",
            "f64",
            json!([f64::from_bits(1).to_string()]),
        ),
    ] {
        check("Color", &measures, &[f(scope, owner, ty, values)]);
    }
    let conflict = [
        f("page", "page", "text", json!(["1"])),
        f("visual", "visual", "i64", json!(["1"])),
    ];
    check("Color", &measures, &conflict);
    let date = f("page", "page", "date", json!(["2026-01-02"]));
    assert!(checked_filter("page", "visual", &date).is_err());
    for name in ["@rfmCount0", "groupCOUNT"] {
        assert!(!pilot_group(name));
    }
    for (ty, value) in [
        ("i64", json!("1")),
        ("f64", json!(f64::from_bits(1).to_string())),
        ("text", Value::Null),
    ] {
        assert!(!pilot_filter(&f("page", "page", ty, json!([value]))));
    }
}
