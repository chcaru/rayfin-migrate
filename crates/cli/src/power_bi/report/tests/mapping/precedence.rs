use super::*;
use join::QueryFailure::{Incomplete, Refused};

struct Script {
    bar: Bar,
    app: Option<Reply>,
    count: Option<Reply>,
    calls: Vec<String>,
}

impl QueryBoundary for Script {
    fn app(&mut self, r: AppRequest<'_>) -> Reply {
        self.calls.push(format!("app:{}", r.visual()));
        if r.visual() == BAR
            && let Some(reply) = self.app.take()
        {
            return reply;
        }
        self.bar.app(r)
    }

    fn count(&mut self, r: CountPlan<'_>) -> Reply {
        self.calls.push(format!("count:{}", r.visual()));
        if r.visual() == BAR
            && let Some(reply) = self.count.take()
        {
            return reply;
        }
        self.bar.count(r)
    }
}

#[test]
fn typed_reply_precedence_preserves_only_verified_evidence() {
    use G1Class::{ColumnMapping, RowCount};
    use Outcome::{ProducedNotCompared as Hold, ProducedValuesFailed as Fail};
    use Reason::{AppQueryRefused, CompletenessUndecided, RevisionMismatch, UnknownShape};

    let rows = [(0, Some(1730.991)), (1, Some(1732.)), (2, Some(1734.69))];
    let failure = |revision, failure| Reply {
        revision,
        result: Err(failure),
    };
    for (case, outcome, reason, counts, counted) in [
        (
            "incomplete",
            Hold,
            CompletenessUndecided,
            (Some(3), None, None),
            false,
        ),
        (
            "count revision",
            Hold,
            RevisionMismatch,
            (Some(3), Some(3), None),
            true,
        ),
        (
            "wrong alias",
            Fail,
            Reason::Mismatch(ColumnMapping),
            (Some(3), None, None),
            false,
        ),
        (
            "unknown shape",
            Hold,
            UnknownShape,
            (None, None, None),
            false,
        ),
        (
            "empty app",
            Fail,
            Reason::Mismatch(RowCount),
            (Some(3), Some(0), Some(3)),
            true,
        ),
        (
            "zero count",
            Fail,
            Reason::Mismatch(RowCount),
            (Some(0), Some(3), Some(0)),
            true,
        ),
        (
            "nonzero count",
            Hold,
            CompletenessUndecided,
            (Some(0), Some(3), Some(3)),
            true,
        ),
        (
            "uncertified",
            Hold,
            CompletenessUndecided,
            (Some(0), Some(3), None),
            true,
        ),
        (
            "certified",
            Fail,
            Reason::Mismatch(RowCount),
            (Some(0), Some(3), None),
            true,
        ),
        ("engine", Fail, AppQueryRefused, (None, None, None), false),
        (
            "unverified engine",
            Hold,
            RevisionMismatch,
            (None, None, None),
            false,
        ),
    ] {
        let mut doc = capture();
        let mut script = Script {
            bar: Bar::new(&rows, 3),
            app: None,
            count: None,
            calls: vec![],
        };
        let mut settings = settings();
        match case {
            "incomplete" => script.app = Some(failure(Revision::Verified, Incomplete)),
            "count revision" => {
                let mut count = reply(
                    &[("[GroupCount]", NativeType::I64)],
                    [vec![Atom::Integer(3)]],
                );
                count.revision = Revision::Mismatch;
                script.count = Some(count);
            }
            "wrong alias" | "unknown shape" => {
                script.app = Some(reply(
                    &[("[wrong]", NativeType::Text), COLUMNS[1]],
                    [vec![Atom::Text("invented".into()), Atom::Real(1.)]],
                ));
                let bar = &mut doc["pages"][0]["visuals"][1];
                if case == "unknown shape" {
                    bar["status"] = json!("unknownShape");
                    bar["reason"] = json!("unknownShape");
                    bar["rows"] = json!([]);
                    bar["window"] = Value::Null;
                } else {
                    bar["columns"][0]["type"] = json!("unread");
                    for row in bar["rows"].as_array_mut().unwrap() {
                        row["cells"][0] = Value::Null;
                    }
                    bar["status"] = json!("windowed");
                    bar["reason"] = json!("windowed");
                    bar["window"] = json!({"mode":"prefix","offset":0,"shownDetailRows":3,
                        "totalDetailRows":4,"sort":null,"requested":null,"basis":null});
                }
            }
            "empty app" => script.bar.rows.clear(),
            "engine" => script.app = Some(failure(Revision::Verified, Refused)),
            "unverified engine" => script.app = Some(failure(Revision::Mismatch, Refused)),
            _ => {
                bar_rows(&mut doc, &[]);
                complete_bar(&mut doc, 0);
                match case {
                    "zero count" => script.bar.count = 0,
                    "nonzero count" => {}
                    _ => {
                        script.count = Some(failure(Revision::Verified, Incomplete));
                        if case == "certified" {
                            settings.no_reduction = &[(PAGE, BAR)];
                        }
                    }
                }
            }
        }
        let card = with_capture(&fixture(), &doc, |p, e| p.compare(e, settings, &mut script));
        let bar = visual(&card, BAR);
        assert_eq!(
            (bar.outcome, bar.reasons),
            (outcome, vec![reason]),
            "{case}"
        );
        assert_eq!(
            (bar.capture_rows, bar.candidate_rows, bar.independent_count),
            counts,
            "{case}"
        );
        assert_eq!(
            (bar.evidence, bar.window_check, bar.measures),
            (None, None, vec![amount_stub()]),
            "{case}"
        );
        let line = visual(&card, LINE);
        assert_eq!(
            (
                line.outcome,
                line.reasons,
                line.capture_rows,
                line.candidate_rows,
                line.independent_count
            ),
            (
                Outcome::ProducedValuesMatched,
                vec![],
                Some(3),
                Some(3),
                Some(3)
            ),
            "{case}"
        );
        let mut expected = vec![format!("app:{CARD}"), format!("app:{BAR}")];
        if counted {
            expected.push(format!("count:{BAR}"));
        }
        expected.extend([format!("app:{LINE}"), format!("count:{LINE}")]);
        assert_eq!(script.calls, expected, "{case}");
    }
}

#[test]
fn typed_text_measure_is_judged_and_written() {
    let mut doc = capture();
    let bar = &mut doc["pages"][0]["visuals"][1];
    bar["columns"][1]["type"] = json!("text");
    for (row, value) in bar["rows"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .zip(["A", "B", "C"])
    {
        row["cells"][1] = json!(value);
    }
    let mut script = Script {
        bar: Bar::new(&[], 3),
        app: Some(reply(
            &[COLUMNS[0], ("[value0]", NativeType::Text)],
            ["A", "b", "C"]
                .into_iter()
                .enumerate()
                .map(|(i, value)| vec![Atom::Integer(i as i64), Atom::Text(value.into())]),
        )),
        count: None,
        calls: vec![],
    };
    let card = with_capture(&fixture(), &doc, |p, e| {
        p.compare(e, settings(), &mut script)
    });
    let bar = visual(&card, BAR);
    assert_eq!(bar.outcome, Outcome::ProducedValuesFailed);
    assert_eq!(bar.reasons, [Reason::Mismatch(G1Class::MeasureValues)]);
    assert_eq!(bar.measure_ids, [AMOUNT]);
    assert_eq!(
        bar.measures,
        [ReportMeasure {
            column: AMOUNT.into(),
            compared_cells: 3,
            compared_detail_cells: 3,
            identical_cells: 2,
            non_null_cells: 3,
            mixed_type_cells: 0,
            max_absolute_difference: None,
        }]
    );
}

#[test]
fn projected_text_and_numeric_measures_keep_separate_pairs_including_the_total() {
    use join::project_result;
    use rfm_powerbi::{
        comparison::{Candidate, NativeTable, compare_visual},
        produce::ColumnBinding,
    };

    const LABEL: &str = r#"["measure","Invented","Label",null]"#;
    let columns = [
        ("[group0]", "Bucket", "group"),
        ("[value0]", "Amount Total", "measure"),
        ("[value1]", "Label", "measure"),
    ]
    .map(|(alias, field, role)| ColumnBinding {
        result_column: alias.into(),
        table: "Invented".into(),
        field: field.into(),
        role,
        aggregate: None,
    });
    let mut doc = capture();
    bar_rows(&mut doc, &[(0, Some(5.)), (1, Some(7.))]);
    complete_bar(&mut doc, 2);
    let bar = &mut doc["pages"][0]["visuals"][1];
    bar["columns"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id":LABEL,"type":"text","role":"measure"}));
    bar["rows"][0]["cells"]
        .as_array_mut()
        .unwrap()
        .push(json!("same"));
    bar["rows"][1]["cells"]
        .as_array_mut()
        .unwrap()
        .push(json!(null));
    bar["rows"]
        .as_array_mut()
        .unwrap()
        .push(json!({"role":"grandTotal","level":null,"cells":[null,"12","total"]}));
    let reference = Capture::parse(&serde_json::to_vec(&doc).unwrap()).unwrap();
    let mut typed = reply(
        &[("[value1]", NativeType::Text), COLUMNS[0], COLUMNS[1]],
        [
            vec![Atom::Text("same".into()), Atom::Integer(0), Atom::Real(5.)],
            vec![Atom::Blank, Atom::Integer(1), Atom::Real(7.)],
            vec![Atom::Text("changed".into()), Atom::Blank, Atom::Real(12.)],
        ],
    )
    .result
    .unwrap();
    typed.rows[2].band = Band::GrandTotal;
    let projected = project_result(&columns, typed).unwrap();
    let ids = [AMOUNT.to_owned(), LABEL.to_owned()];
    for compare in [true, false] {
        let captured = reference.pages()[0]
            .visuals()
            .iter()
            .find(|v| v.id() == BAR)
            .unwrap();
        let mut values = compare_visual(
            Some(captured),
            Candidate::Complete {
                table: NativeTable::new(projected.columns().to_vec(), projected.rows().to_vec())
                    .unwrap(),
                full_count: Some(2),
            },
        );
        assert_eq!(values.reasons, [Reason::Mismatch(G1Class::MeasureValues)]);
        if !compare {
            values.outcome = Outcome::ProducedNotCompared;
            values.reasons = vec![Reason::CompletenessUndecided];
        }
        let judged = join::VisualResult {
            id: BAR.into(),
            refusal: None,
            values,
            capture_detail_rows: Some(2),
            candidate_detail_rows: Some(2),
            full_count: Some(2),
            window: WindowCheck::NotCompared,
            count_disposition: Some(join::CountDisposition::Read),
        };
        let card = card_visual(
            PAGE,
            format!("{PAGE}/{BAR}"),
            judged,
            ids.clone().into(),
            true,
        );
        assert_eq!(
            (card.outcome, card.reasons.as_slice()),
            if compare {
                (
                    Outcome::ProducedValuesFailed,
                    &[Reason::Mismatch(G1Class::MeasureValues)][..],
                )
            } else {
                (
                    Outcome::ProducedNotCompared,
                    &[Reason::CompletenessUndecided][..],
                )
            }
        );
        assert_eq!(card.measure_ids, ids);
        assert_eq!(
            card.measures,
            if compare {
                [
                    ReportMeasure {
                        column: AMOUNT.into(),
                        compared_cells: 3,
                        compared_detail_cells: 2,
                        identical_cells: 3,
                        non_null_cells: 3,
                        mixed_type_cells: 0,
                        max_absolute_difference: Some(0.),
                    },
                    ReportMeasure {
                        column: LABEL.into(),
                        compared_cells: 3,
                        compared_detail_cells: 2,
                        identical_cells: 2,
                        non_null_cells: 2,
                        mixed_type_cells: 0,
                        max_absolute_difference: None,
                    },
                ]
            } else {
                [amount_stub(), held_measure(LABEL)]
            }
        );
    }
}
