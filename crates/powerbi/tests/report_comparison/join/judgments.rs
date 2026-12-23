use super::*;

#[test]
fn independent_saved_state_holds_rekeyed_disagreement() {
    let project = project();
    let mut transport = Fake {
        count: Some(3),
        ..Default::default()
    };
    for (part, replacement) in [
        ("locale", json!("fr-FR")),
        ("viewport", json!([1281, 720])),
        ("securityContext", json!("other")),
        ("sort", json!([])),
        ("slicers", json!([1])),
        ("drill", json!([1])),
    ] {
        let mut doc = capture();
        doc["pages"][0]["state"][part]["value"] = replacement;
        if part == "sort" {
            doc["pages"][0]["visuals"][3]["window"]["sort"] = Value::Null;
        }
        rekey(&mut doc);
        let cap = record(&doc);
        let result = project.compare(Evidence::Capture(&cap), settings(), &mut transport);
        assert_eq!(
            visual(&result, BAR).values.reasons,
            [Reason::UnsupportedState],
            "{part}"
        );
    }
    for (part, replacement) in [("values", json!(["Omit"])), ("ownerId", json!("other"))] {
        let mut doc = capture();
        doc["pages"][0]["state"]["filters"]["value"][0][part] = replacement;
        rekey(&mut doc);
        let cap = record(&doc);
        let result = project.compare(Evidence::Capture(&cap), settings(), &mut transport);
        assert_eq!(
            visual(&result, BAR).values.reasons,
            [Reason::UnsupportedState],
            "{part}"
        );
    }
}

#[test]
fn pbir_state_and_clock_cannot_be_assumed() {
    let variant = ProjectVariant::new("clock");
    let path = variant
        .0
        .join("Invented.SemanticModel/definition/tables/Invented.tmdl");
    let original = fs::read_to_string(&path).unwrap();
    let cap = record(&capture());
    let mut transport = Fake {
        count: Some(3),
        ..Default::default()
    };
    for (expression, expected) in [
        ("[Amount Parentheses]", Outcome::ProducedValuesMatched),
        ("[Amount Percent]", Outcome::ProducedNotCompared),
        ("UNVERIFIED(42)", Outcome::ProducedNotCompared),
    ] {
        let text = original
            .replace(
                "'Amount Total' = SUM('Invented'[Amount])",
                &format!("'Amount Total' = {expression}"),
            )
            .replace(
                "'Amount Percent' = SUM('Invented'[Amount])",
                "'Amount Percent' = TODAY()",
            );
        fs::write(&path, text).unwrap();
        let project = variant.open();
        let run = project.compare(Evidence::Capture(&cap), settings(), &mut transport);
        let result = &visual(&run, BAR).values;
        assert_eq!(result.outcome, expected);
        if expected == Outcome::ProducedNotCompared {
            assert_eq!(result.reasons, [Reason::ClockDependent]);
        }
    }
}

#[test]
fn counts_are_independent_and_do_not_erase_reduction() {
    let project = project();
    let cap = record(&capture());
    let bound = Evidence::Capture(&cap);
    let mut transport = Fake::default();
    let run = |t: &mut Fake| project.compare(bound, settings(), t);
    let result = run(&mut transport);
    for id in [CARD, BAR, LINE] {
        // The scalar claims completeness; an unchecked claim is still not evidence.
        assert_eq!(
            visual(&result, id).values.reasons,
            [Reason::CompletenessUndecided]
        );
    }
    transport.count = Some(2);
    assert_eq!(
        visual(&run(&mut transport), BAR).values.reasons,
        [Reason::CompletenessUndecided]
    );
    transport.count = Some(4);
    assert_eq!(
        visual(&run(&mut transport), BAR).values.reasons,
        [Reason::CompletenessUndecided]
    );
    transport.extra = true;
    assert_eq!(
        visual(&run(&mut transport), BAR).values.reasons,
        [Reason::ReductionPossible]
    );
    transport.changed_value = true;
    assert_eq!(
        visual(&run(&mut transport), BAR).values.reasons,
        [Reason::DiffersUnderReduction]
    );
    transport.wrong_schema = true;
    transport.count = None;
    let wrong = run(&mut transport);
    assert_eq!(
        visual(&wrong, BAR).values.reasons,
        [Reason::Mismatch(G1Class::ColumnMapping)]
    );
    assert_eq!(
        visual(&wrong, BAR).values.outcome,
        Outcome::ProducedValuesFailed
    );
    transport.wrong_schema = false;
    transport.extra = false;
    transport.changed_value = false;
    transport.count = Some(-1);
    let negative = run(&mut transport);
    assert_eq!(visual(&negative, BAR).full_count, None);
    assert_eq!(
        visual(&negative, BAR).values.reasons,
        [Reason::CompletenessUndecided]
    );
    transport.count = Some(3);
    for shape in [
        CountShape::WrongName,
        CountShape::WrongType,
        CountShape::ExtraRow,
        CountShape::ExtraColumn,
        CountShape::Total,
    ] {
        transport.count_shape = Some(shape);
        let out = run(&mut transport);
        assert_eq!(visual(&out, BAR).full_count, None, "{shape:?}");
        assert_eq!(
            visual(&out, BAR).values.reasons,
            [Reason::CompletenessUndecided]
        );
    }
    transport.count_shape = None;
    let attested = Settings {
        no_reduction: &[(PAGE, CARD)],
        ..settings()
    };
    transport.count = None;
    for pair in [(PAGE, BAR), ("elsewhere", CARD)] {
        let result = project.compare(
            bound,
            Settings {
                no_reduction: &[pair],
                ..settings()
            },
            &mut transport,
        );
        assert_eq!(
            visual(&result, CARD).values.reasons,
            [Reason::CompletenessUndecided],
            "{pair:?}"
        );
    }
    let result = project.compare(bound, attested, &mut transport);
    assert_eq!(
        visual(&result, CARD).values.outcome,
        Outcome::ProducedValuesMatched
    );
    transport.count = Some(3);
    transport.card_count = Some(0);
    let result = project.compare(bound, attested, &mut transport);
    assert_eq!(
        visual(&result, CARD).values.reasons,
        [Reason::CompletenessUndecided]
    );
}

#[test]
fn count_disposition_is_retained_without_convicting_the_app() {
    let project = project();
    let cap = record(&capture());
    for (failure, shape, disposition) in [
        (
            Some(QueryFailure::Refused),
            None,
            CountDisposition::QueryFailed(QueryFailure::Refused),
        ),
        (
            Some(QueryFailure::TimedOut),
            None,
            CountDisposition::QueryFailed(QueryFailure::TimedOut),
        ),
        (
            Some(QueryFailure::NotRun),
            None,
            CountDisposition::QueryFailed(QueryFailure::NotRun),
        ),
        (
            None,
            Some(CountShape::WrongName),
            CountDisposition::InvalidShape,
        ),
    ] {
        let mut fake = Fake {
            count: Some(3),
            count_failure: failure,
            count_shape: shape,
            ..Default::default()
        };
        let out = project.compare(
            Evidence::Capture(&cap),
            Settings {
                no_reduction: &[(PAGE, CARD)],
                ..settings()
            },
            &mut fake,
        );
        assert_eq!(
            visual(&out, CARD).values.outcome,
            Outcome::ProducedValuesMatched
        );
        assert_eq!(visual(&out, CARD).full_count, None);
        assert_eq!(visual(&out, CARD).count_disposition, Some(disposition));
        assert_eq!(
            visual(&out, BAR).values.outcome,
            Outcome::ProducedNotCompared
        );
        assert_eq!(
            visual(&out, BAR).values.reasons,
            [Reason::CompletenessUndecided]
        );
        assert_eq!(visual(&out, BAR).count_disposition, Some(disposition));
    }
}

#[test]
fn typed_empty_is_not_truncation_and_hidden_unknown_window_never_matches() {
    let project = project();
    let mut doc = capture();
    let bar = &mut doc["pages"][0]["visuals"][1];
    bar["window"]["totalDetailRows"] = json!(4);
    let mut fake = Fake {
        count: Some(3),
        ..Default::default()
    };
    let cap = record(&doc);
    let shown = project.compare(Evidence::Capture(&cap), settings(), &mut fake);
    assert_eq!(visual(&shown, BAR).values.reasons, [Reason::Windowed]);
    assert!(!fake.counts.iter().any(|id| id == BAR));

    let bar = &mut doc["pages"][0]["visuals"][1];
    bar["rows"] = json!([]);
    bar["status"] = json!("noData");
    bar["reason"] = json!("bothTablesEmpty");
    bar["window"] = json!({"mode":"complete","offset":0,"shownDetailRows":0,
        "totalDetailRows":0,"sort":[],"requested":null,"basis":"noReduction"});
    let cap = record(&doc);
    let bound = Evidence::Capture(&cap);
    let mut fake = Fake {
        empty: true,
        count: Some(0),
        ..Default::default()
    };
    let shown = project.compare(bound, settings(), &mut fake);
    let empty = visual(&shown, BAR);
    assert_eq!(
        (empty.values.reference_rows, empty.values.candidate_rows),
        (Some(0), Some(0))
    );
    assert_eq!(empty.values.reasons, [Reason::BothTablesEmpty]);
    fake.empty = false;
    let shown = project.compare(bound, settings(), &mut fake);
    assert_eq!(
        visual(&shown, BAR).values.outcome,
        Outcome::ProducedValuesFailed
    );
    assert_eq!(
        visual(&shown, BAR).values.reasons,
        [Reason::Mismatch(G1Class::RowCount)]
    );
    fake.failure = Some(QueryFailure::Incomplete);
    let shown = project.compare(bound, settings(), &mut fake);
    assert_eq!(visual(&shown, BAR).values.candidate_rows, None);
    assert_eq!(
        visual(&shown, BAR).values.reasons,
        [Reason::CompletenessUndecided]
    );
}

#[test]
fn outcomes_require_current_verification_and_keep_refusals_first() {
    let project = project();
    let bound = Evidence::Missing;
    let mut transport = Fake {
        failure: Some(QueryFailure::Refused),
        ..Default::default()
    };
    let run = |evidence, t: &mut Fake| project.compare(evidence, settings(), t);
    for (error, reason) in [
        (QueryFailure::Refused, Reason::AppQueryRefused),
        (QueryFailure::TimedOut, Reason::QueryTimedOut),
        (QueryFailure::MemoryLimit, Reason::QueryMemoryLimit),
    ] {
        transport.failure = Some(error);
        for evidence in [bound, Evidence::Invalid] {
            let result = run(evidence, &mut transport);
            assert_eq!(visual(&result, BAR).values.reasons, [reason]);
            assert_eq!(
                visual(&result, BAR).values.outcome,
                Outcome::ProducedValuesFailed
            );
            assert_eq!(result.outcome, RollUp::Failed);
            assert_eq!(visual(&result, TABLE).values.outcome, Outcome::NotProduced);
        }
    }
    let cap = record(&capture());
    transport.failure = Some(QueryFailure::NotRun);
    let result = run(Evidence::Capture(&cap), &mut transport);
    assert_eq!(visual(&result, BAR).values.reasons, [Reason::QueryNotRun]);
    let result = run(Evidence::Missing, &mut transport);
    assert_eq!(visual(&result, BAR).values.reasons, [Reason::NoRecord]);
    transport.failure = Some(QueryFailure::Refused);
    transport.app_revision = Some(Revision::Mismatch);
    let result = run(bound, &mut transport);
    assert_eq!(
        visual(&result, BAR).values.reasons,
        [Reason::RevisionMismatch]
    );
    assert_eq!(result.outcome, RollUp::NotCompared);
    transport.app_revision = None;
    transport.failure = None;
    assert_eq!(
        visual(&run(Evidence::Invalid, &mut transport), BAR)
            .values
            .reasons,
        [Reason::CaptureFailed]
    );
}
