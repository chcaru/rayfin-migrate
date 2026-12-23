use super::*;

#[test]
fn two_chart_requests_and_counts_are_owned_by_exact_name() {
    let variant = ProjectVariant::new("distinct");
    let path = variant.visual(LINE);
    fs::write(
        &path,
        fs::read_to_string(&path)
            .unwrap()
            .replace("Amount Total", "Amount Parentheses"),
    )
    .unwrap();
    let path = variant
        .0
        .join("Invented.SemanticModel/definition/tables/Invented.tmdl");
    fs::write(
        &path,
        fs::read_to_string(&path)
            .unwrap()
            .replace("'Amount Parentheses' = SUM(", "'Amount Parentheses' = MAX(")
            .replace("0.00;(0.00);\"-\"", "#,##0.00"),
    )
    .unwrap();
    let project = variant.open();
    let mut doc = capture();
    doc["pages"][0]["visuals"][2]["columns"][1]["id"] = json!(projection_id(
        "Invented",
        "Amount Parentheses",
        Projection::Measure
    ));
    let capture = record(&doc);
    let mut transport = Fake {
        count: Some(3),
        distinct_line: true,
        ..Default::default()
    };
    let bound = Evidence::Capture(&capture);
    let result = project.compare(bound, settings(), &mut transport);
    for id in [BAR, LINE] {
        let v = visual(&result, id);
        assert_eq!(
            v.values.outcome,
            Outcome::ProducedValuesMatched,
            "{id}: {:?}",
            v.values.reasons
        );
        assert_eq!(v.full_count, Some(3));
    }
    assert_eq!(transport.counts, [CARD, BAR, LINE]);
    for (id, measure) in [(BAR, "Amount Total"), (LINE, "Amount Parentheses")] {
        let (_, _, dax) = transport
            .calls
            .iter()
            .find(|(owner, _, _)| owner == id)
            .unwrap();
        assert!(dax.contains(&format!("[{measure}]")), "{id}: {dax}");
    }
    let production = rfm_powerbi::produce::open(&variant.0, Entry::Project).unwrap();
    for (id, name, dax) in &transport.calls {
        let binding = production.bindings.lookup(PAGE, id).unwrap();
        assert_eq!(name, &binding.query);
        assert_eq!(
            Some(dax),
            production.app_input.query(name).unwrap().dax.as_ref()
        );
    }
    assert_ne!(transport.calls[1].1, transport.calls[2].1);
    assert_ne!(transport.calls[1].2, transport.calls[2].2);
    transport.swap = true;
    let result = project.compare(bound, settings(), &mut transport);
    for id in [BAR, LINE] {
        assert_eq!(
            visual(&result, id).values.outcome,
            Outcome::ProducedValuesFailed,
            "{id}"
        );
        assert_eq!(
            visual(&result, id).values.reasons,
            [Reason::Mismatch(G1Class::MeasureValues)]
        );
    }
    transport.swap = false;
    transport.changed_value = true;
    let result = project.compare(bound, settings(), &mut transport);
    assert_eq!(
        visual(&result, BAR).values.outcome,
        Outcome::ProducedValuesFailed
    );
    assert_eq!(
        visual(&result, BAR).values.reasons,
        [Reason::Mismatch(G1Class::MeasureValues)]
    );
    assert_eq!(
        visual(&result, LINE).values.outcome,
        Outcome::ProducedValuesMatched
    );
}

#[test]
fn named_scope_does_not_depend_on_capture() {
    let project = project();
    let mut transport = Fake {
        count: Some(3),
        ..Default::default()
    };
    let mut doc = capture();
    let result = project.compare(Evidence::Missing, settings(), &mut transport);
    assert_eq!(result.pages[0].id, PAGE);
    assert_eq!(result.pages[0].visuals.len(), 4);
    assert_eq!(
        visual(&result, TABLE).refusal.as_deref(),
        Some("typeNotMapped")
    );
    assert_eq!(visual(&result, BAR).values.reasons, [Reason::NoRecord]);
    assert_eq!(result.outcome, RollUp::NotCompared);

    let other_page = PAGE.to_ascii_uppercase();
    doc["pages"][0]["pageId"] = json!(other_page);
    doc["pages"][0]["state"]["filters"]["value"][0]["ownerId"] = json!(other_page);
    rekey(&mut doc);
    let cap = record(&doc);
    let result = project.compare(Evidence::Capture(&cap), settings(), &mut transport);
    assert!(result.pages[0].missing);
    assert_eq!(result.extra_pages, [other_page]);
    assert_eq!(result.pages[0].visuals.len(), 4);
    assert_eq!(visual(&result, BAR).values.reasons, [Reason::NoRecord]);
    assert_eq!(result.outcome, RollUp::NotCompared);

    let mut doc = capture();
    doc["pages"][0]["visuals"][1]["kind"] = json!("lineChart");
    let other_visual = LINE.to_ascii_uppercase();
    doc["pages"][0]["visuals"][2]["sdkVisualId"] = json!(other_visual);
    let cap = record(&doc);
    let result = project.compare(Evidence::Capture(&cap), settings(), &mut transport);
    assert_eq!(visual(&result, BAR).values.reasons, [Reason::Unbound]);
    assert_eq!(visual(&result, LINE).values.reasons, [Reason::NoRecord]);
    assert_eq!(result.pages[0].extra_visuals, [other_visual]);
}

#[test]
fn groups_hidden_and_nondata_do_not_create_scope() {
    let variant = ProjectVariant::new("scope");
    for (id, what) in [
        (CARD, "hidden"),
        (BAR, "hidden"),
        (LINE, "group"),
        (TABLE, "shape"),
    ] {
        let path = variant.visual(id);
        let mut visual: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        match what {
            "hidden" => visual["isHidden"] = json!(true),
            "group" => {
                visual.as_object_mut().unwrap().remove("visual");
                visual["visualGroup"] = json!({"displayName":"Toy group","groupMode":"ScaleMode"});
            }
            _ => visual["visual"] = json!({"visualType":"shape"}),
        }
        fs::write(&path, serde_json::to_vec(&visual).unwrap()).unwrap();
    }
    let project = variant.open();
    let mut transport = Fake::default();
    let out = project.compare(Evidence::Missing, settings(), &mut transport);
    assert!(out.pages[0].visuals.is_empty());
    for (name, reason) in [
        (CARD, Exclusion::Hidden),
        (BAR, Exclusion::Hidden),
        (LINE, Exclusion::Group),
        (TABLE, Exclusion::NonData),
    ] {
        assert!(out.pages[0].excluded.contains(&(name.into(), reason)));
    }
    assert_eq!(out.outcome, RollUp::NotCompared);
    assert!(transport.calls.is_empty());
}

#[test]
fn group_members_from_pbir_are_refused_or_hidden() {
    for (case, hide_parent, hide_grandparent) in [
        ("visible-group", false, false),
        ("hidden-group", true, false),
        ("hidden-grandparent", false, true),
    ] {
        let variant = ProjectVariant::new(case);
        for (id, parent, hidden) in [
            (LINE, hide_grandparent.then_some(CARD), hide_parent),
            (CARD, None, hide_grandparent),
        ] {
            if id == CARD && !hide_grandparent {
                continue;
            }
            let path = variant.visual(id);
            let mut def: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
            def.as_object_mut().unwrap().remove("visual");
            def["visualGroup"] = json!({"displayName":"Toy group","groupMode":"ScaleMode"});
            def["isHidden"] = json!(hidden);
            if let Some(parent) = parent {
                def["parentGroupName"] = json!(parent);
            }
            fs::write(path, serde_json::to_vec(&def).unwrap()).unwrap();
        }
        let path = variant.visual(TABLE);
        let mut def: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        def["parentGroupName"] = json!(LINE);
        fs::write(path, serde_json::to_vec(&def).unwrap()).unwrap();

        let cap = record(&capture());
        let mut transport = Fake {
            count: Some(3),
            ..Default::default()
        };
        let out = variant
            .open()
            .compare(Evidence::Capture(&cap), settings(), &mut transport);
        assert_eq!(
            visual(&out, BAR).values.outcome,
            Outcome::ProducedValuesMatched
        );
        assert!(
            out.pages[0]
                .excluded
                .contains(&(LINE.into(), Exclusion::Group))
        );
        if hide_parent || hide_grandparent {
            assert!(
                out.pages[0]
                    .excluded
                    .contains(&(TABLE.into(), Exclusion::Hidden)),
                "{case}"
            );
            assert_eq!(out.outcome, RollUp::Matched);
        } else {
            assert_eq!(out.outcome, RollUp::PartiallyCompared, "{case}");
            assert_eq!(out.pages[0].outcome, RollUp::PartiallyCompared);
            assert_eq!(visual(&out, TABLE).refusal.as_deref(), Some("visualGroup"));
        }
        assert!(transport.calls.iter().all(|(id, _, _)| id != TABLE));
    }
}

#[test]
fn duplicate_pbir_name_is_not_a_binding() {
    let variant = ProjectVariant::new("duplicate");
    let path = variant.visual(LINE);
    fs::write(&path, fs::read_to_string(&path).unwrap().replace(LINE, BAR)).unwrap();
    let cap = record(&capture());
    let mut transport = Fake {
        count: Some(3),
        ..Default::default()
    };
    let out = variant
        .open()
        .compare(Evidence::Capture(&cap), settings(), &mut transport);
    assert_eq!(
        out.pages[0].visuals.iter().filter(|v| v.id == BAR).count(),
        2
    );
    assert!(
        out.pages[0]
            .visuals
            .iter()
            .filter(|v| v.id == BAR)
            .all(|v| v.values.reasons == [Reason::AmbiguousResult])
    );
    assert!(transport.calls.iter().all(|(id, _, _)| id != BAR));
}

#[test]
fn rejected_visual_folder_refuses_to_open_before_scope_is_available() {
    let variant = ProjectVariant::new("rejected-visual-folder");
    let rejected = variant.visual("invented\u{85}visual");
    fs::create_dir_all(rejected.parent().unwrap()).unwrap();
    fs::copy(variant.visual(BAR), rejected).unwrap();
    assert!(matches!(
        ComparisonProject::open(&variant.0, Entry::Project),
        Err(OpenError::Project(error)) if error.code().as_str() == "PBI0006"
    ));
}
