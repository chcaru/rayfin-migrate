use super::{
    evidence::{compare, edit, set_bar_sort},
    *,
};

fn bar(doc: &mut Value) -> &mut Value {
    &mut doc["pages"][0]["visuals"][1]
}

fn default_bar(case: &str) -> (ProjectVariant, Value) {
    let variant = ProjectVariant::new(case);
    edit(&variant.visual(BAR), |v| {
        set_bar_sort(&mut v["visual"], true)
    });
    let mut doc = capture();
    bar(&mut doc)["rows"].as_array_mut().unwrap().reverse();
    bar(&mut doc)["window"]["requested"]["count"] = json!(1000);
    (variant, doc)
}

fn counted() -> Fake {
    Fake {
        count: Some(3),
        ..Default::default()
    }
}

#[test]
fn default_bar_compares_by_group_with_a_separate_equal_count() {
    let (variant, doc) = default_bar("default-below-request");
    let project = variant.open();
    let mut fake = counted();
    let out = compare(&project, &doc, &mut fake);
    let target = visual(&out, BAR);
    assert_eq!(
        target.values.outcome,
        Outcome::ProducedValuesMatched,
        "default-below-request: {:?}",
        target.values.reasons
    );
    assert_eq!(target.full_count, Some(3));
    assert_eq!(target.count_disposition, Some(CountDisposition::Read));
    fake.changed_value = true;
    assert_eq!(
        visual(&compare(&project, &doc, &mut fake), BAR)
            .values
            .outcome,
        Outcome::ProducedValuesFailed
    );

    let model = variant
        .0
        .join("Invented.SemanticModel/definition/tables/Invented.tmdl");
    let text = fs::read_to_string(&model).unwrap();
    fs::write(
        &model,
        text.replace(
            "\t\tsourceColumn: Bucket",
            "\t\tsourceColumn: Bucket\n\t\tsortByColumn: RowKey",
        ),
    )
    .unwrap();
    let produced = rfm_powerbi::produce::open(&variant.0, Entry::Project).unwrap();
    let binding = produced.bindings.lookup(PAGE, BAR).unwrap();
    assert!(
        binding
            .columns
            .iter()
            .any(|c| c.role == "sort" && c.field == "RowKey")
    );
    fake.changed_value = false;
    fake.bar_sort_column = true;
    assert_eq!(
        visual(&compare(&variant.open(), &doc, &mut fake), BAR)
            .values
            .outcome,
        Outcome::ProducedValuesMatched,
        "auxiliary sort alias"
    );
}

#[test]
fn default_bar_holds_without_both_below_limit_numbers() {
    let (variant, doc) = default_bar("default-request-proof");
    let project = variant.open();
    for (case, requested, shown) in [
        ("at-limit", json!({"kind":"Sample","count":3}), json!(3)),
        ("over-limit", json!({"kind":"Sample","count":2}), json!(3)),
        ("no-request", Value::Null, json!(3)),
        (
            "unknown-limit",
            json!({"kind":"Sample","count":null}),
            json!(3),
        ),
        (
            "unknown-shown",
            json!({"kind":"Sample","count":1000}),
            Value::Null,
        ),
    ] {
        let mut doc = doc.clone();
        let window = &mut bar(&mut doc)["window"];
        window["requested"] = requested;
        window["shownDetailRows"] = shown;
        let mut fake = counted();
        let out = compare(&project, &doc, &mut fake);
        assert_eq!(
            visual(&out, BAR).values.reasons,
            [Reason::CompletenessUndecided],
            "{case}"
        );
        assert!(fake.counts.iter().all(|id| id != BAR), "{case}");
    }
}

#[test]
fn default_bar_does_not_replace_count_or_group_validation() {
    let (variant, mut doc) = default_bar("default-count-proof");
    let project = variant.open();
    for (case, mut fake, expected) in [
        ("missing", Fake::default(), Reason::CompletenessUndecided),
        (
            "failed",
            Fake {
                count_failure: Some(QueryFailure::Refused),
                ..counted()
            },
            Reason::CompletenessUndecided,
        ),
        (
            "stale",
            Fake {
                count_revision: Some(Revision::Mismatch),
                ..counted()
            },
            Reason::RevisionMismatch,
        ),
        (
            "larger",
            Fake {
                count: Some(4),
                ..counted()
            },
            Reason::CompletenessUndecided,
        ),
        (
            "smaller",
            Fake {
                count: Some(2),
                ..counted()
            },
            Reason::CompletenessUndecided,
        ),
    ] {
        let out = compare(&project, &doc, &mut fake);
        assert_eq!(visual(&out, BAR).values.reasons, [expected], "{case}");
        assert!(fake.counts.iter().any(|id| id == BAR), "{case}");
    }
    let reference = bar(&mut doc);
    reference["rows"].as_array_mut().unwrap().truncate(2);
    reference["window"]["shownDetailRows"] = json!(2);
    assert_eq!(
        visual(&compare(&project, &doc, &mut counted()), BAR)
            .values
            .reasons,
        [Reason::ReductionPossible]
    );
    bar(&mut doc)["columns"][0]["type"] = json!("unread");
    assert_eq!(
        visual(&compare(&project, &doc, &mut counted()), BAR)
            .values
            .reasons,
        [Reason::UnsupportedType]
    );
}

#[test]
fn default_bar_keeps_known_holds_and_requires_request_with_no_reduction() {
    let (variant, mut doc) = default_bar("default-window-reasons");
    let project = variant.open();
    let mut fake = counted();
    let mut windowed = doc.clone();
    let reference = bar(&mut windowed);
    reference["status"] = json!("windowed");
    reference["reason"] = json!("windowed");
    reference["rows"].as_array_mut().unwrap().truncate(2);
    reference["window"] = json!({"mode":"prefix","offset":0,"shownDetailRows":2,
        "totalDetailRows":3,"sort":null,"requested":{"kind":"Sample","count":2},"basis":null});
    assert_eq!(
        visual(&compare(&project, &windowed, &mut fake), BAR)
            .values
            .reasons,
        [Reason::Windowed]
    );
    let mut failed = doc.clone();
    let reference = bar(&mut failed);
    reference["status"] = json!("failed");
    reference["reason"] = json!("unsupportedType");
    reference["rows"] = json!([]);
    reference["window"] = Value::Null;
    assert_eq!(
        visual(&compare(&project, &failed, &mut fake), BAR)
            .values
            .reasons,
        [Reason::UnsupportedType]
    );
    bar(&mut doc)["window"] = json!({"mode":"complete","offset":0,"shownDetailRows":3,
        "totalDetailRows":3,"sort":null,"requested":null,"basis":"noReduction"});
    let attested = Settings {
        no_reduction: &[(PAGE, BAR)],
        ..settings()
    };
    fake.count = None;
    let cap = record(&doc);
    let out = project.compare(Evidence::Capture(&cap), attested, &mut fake);
    assert_eq!(
        visual(&out, BAR).values.reasons,
        [Reason::CompletenessUndecided]
    );

    let reference = bar(&mut doc);
    reference["status"] = json!("noData");
    reference["reason"] = json!("bothTablesEmpty");
    reference["rows"] = json!([]);
    reference["window"]["shownDetailRows"] = json!(0);
    reference["window"]["totalDetailRows"] = json!(0);
    fake.empty = true;
    fake.count = Some(0);
    let cap = record(&doc);
    let out = project.compare(Evidence::Capture(&cap), attested, &mut fake);
    assert_eq!(
        visual(&out, BAR).values.reasons,
        [Reason::CompletenessUndecided]
    );
}

#[test]
fn default_sort_with_two_produced_groups_still_holds_the_page() {
    let (variant, doc) = default_bar("default-two-groups");
    edit(&variant.visual(BAR), |v| {
        v["visual"]["visualType"] = json!("lineChart");
        v["visual"]["query"]["queryState"]["Series"] = json!({"projections":[{
            "field":{"Column":{"Expression":{"SourceRef":{"Entity":"Invented"}},"Property":"Cohort"}},
            "queryRef":"Invented.Cohort"
        }]});
    });
    let produced = rfm_powerbi::produce::open(&variant.0, Entry::Project).unwrap();
    let binding = produced.bindings.lookup(PAGE, BAR).unwrap();
    assert_eq!(
        binding.columns.iter().filter(|c| c.role == "group").count(),
        2
    );
    let out = compare(&variant.open(), &doc, &mut counted());
    assert_eq!(
        visual(&out, LINE).values.reasons,
        [Reason::UnsupportedState],
        "default-two-groups: neighbour"
    );
}

#[test]
fn default_bar_order_is_not_a_capture_state_key() {
    let (variant, doc) = default_bar("default-keyed-order");
    let project = variant.open();
    let key = json!([{
        "columnId":projection_id("Invented", "Bucket", Projection::Group),"direction":"asc"
    }]);
    let mut state_sort = doc.clone();
    state_sort["pages"][0]["state"]["sort"]["value"]
        .as_array_mut()
        .unwrap()
        .push(json!({"visualId":BAR,"keys":key}));
    rekey(&mut state_sort);
    let mut window_sort = doc.clone();
    bar(&mut window_sort)["window"]["sort"] = key;
    for (case, input, certification) in [
        ("state-sort", state_sort, None),
        ("window-sort", window_sort, Some("sort")),
    ] {
        let cap = record(&input);
        assert_eq!(
            cap.pages()[0].unsupported_state_part(),
            certification,
            "{case}"
        );
        let out = project.compare(Evidence::Capture(&cap), settings(), &mut counted());
        assert_eq!(
            visual(&out, BAR).values.reasons,
            [Reason::UnsupportedState],
            "{case}"
        );
    }
    let mut missing = doc;
    missing["pages"][0]["state"]
        .as_object_mut()
        .unwrap()
        .remove("sort");
    assert!(super::super::parse(&missing).is_err());
}
