use std::io::Write as _;

use super::*;

#[test]
fn count_includes_own_visual_filter_but_not_its_neighbors() {
    let variant = ProjectVariant::new("visual-filter-count");
    let page: Value =
        serde_json::from_slice(&fs::read(page_json(&variant, PAGE)).unwrap()).unwrap();
    edit(&variant.visual(LINE), |v| {
        v["filterConfig"] = page["filterConfig"].clone()
    });
    let mut doc = capture();
    let filters = doc["pages"][0]["state"]["filters"]["value"]
        .as_array_mut()
        .unwrap();
    let mut own = filters[0].clone();
    own["scope"] = json!("visual");
    own["ownerId"] = json!(LINE);
    filters.push(own);
    rekey(&mut doc);
    let mut fake = Fake {
        visual_filter: true,
        count: Some(3),
        ..Default::default()
    };
    let out = compare(&variant.open(), &doc, &mut fake);
    assert!(fake.counts.iter().any(|id| id == LINE));
    assert!(fake.counts.iter().any(|id| id == BAR));
    assert_eq!(
        visual(&out, BAR).values.outcome,
        Outcome::ProducedValuesMatched
    );
}

pub(super) fn edit(path: &Path, change: impl FnOnce(&mut Value)) {
    let mut doc = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    change(&mut doc);
    fs::write(path, serde_json::to_vec(&doc).unwrap()).unwrap();
}

fn page_json(variant: &ProjectVariant, page: &str) -> PathBuf {
    variant
        .0
        .join(format!("Invented.Report/definition/pages/{page}/page.json"))
}

pub(super) fn compare(
    project: &ComparisonProject,
    doc: &Value,
    fake: &mut Fake,
) -> ReportComparison {
    let cap = record(doc);
    project.compare(Evidence::Capture(&cap), settings(), fake)
}

fn closed_sibling(
    case: &str,
    change: impl FnOnce(&mut Value, &mut Value),
) -> (ReportComparison, Fake) {
    let kind = if case.starts_with("stacked-") {
        "barChart"
    } else {
        "clusteredBarChart"
    };
    let variant = ProjectVariant::new(case);
    let bar: Value = serde_json::from_slice(&fs::read(variant.visual(BAR)).unwrap()).unwrap();
    let mut doc = capture();
    doc["pages"][0]["state"]["sort"]["value"]
        .as_array_mut()
        .unwrap()
        .retain(|sort| sort["visualId"] != json!(TABLE));
    let sibling = doc["pages"][0]["visuals"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|v| v["sdkVisualId"] == TABLE)
        .unwrap();
    *sibling = json!({
        "sdkVisualId": TABLE, "kind": kind, "status": "unknownShape",
        "reason": "unknownShape", "columns": [], "grainKeys": [], "rows": [],
        "window": null, "provenance": {
            "channel": "pageResult", "binding": "none", "observedAt": null
        }
    });
    edit(&variant.visual(TABLE), |v| {
        let mut next = v["visual"]["query"]["queryState"]["Values"]["projections"][0].clone();
        next["active"] = json!(false);
        v["visual"] = bar["visual"].clone();
        v["visual"]["visualType"] = json!(kind);
        let levels = v["visual"]["query"]["queryState"]["Category"]["projections"]
            .as_array_mut()
            .unwrap();
        levels[0]["active"] = json!(true);
        levels.push(next);
        change(&mut v["visual"], &mut doc["pages"][0]);
    });
    rekey(&mut doc);
    let mut fake = Fake {
        count: Some(3),
        ..Default::default()
    };
    let cap = record(&doc);
    let drill_is_unproved = matches!(case, "assumed-drill" | "observed-drill");
    assert_eq!(
        cap.pages()[0].unsupported_state_part(),
        drill_is_unproved.then_some("drill"),
        "{case}"
    );
    let out = variant
        .open()
        .compare(Evidence::Capture(&cap), settings(), &mut fake);
    (out, fake)
}

pub(super) fn set_bar_sort(bar: &mut Value, default: bool) {
    let query = &mut bar["query"];
    query["sortDefinition"] = json!({
        "isDefaultSort": default,
        "sort": [{
            "field": query["queryState"]["Category"]["projections"][0]["field"],
            "direction": "Ascending"
        }]
    });
}

#[test]
fn closed_neighbor_does_not_hold_the_target() {
    for (case, default_sort) in [
        ("closed-neighbor", false),
        ("stacked-neighbor", false),
        ("refused-default", true),
    ] {
        let (out, fake) = closed_sibling(case, |sibling, _| {
            sibling["query"]["queryState"]["Category"]["showAll"] = json!(true);
            if default_sort {
                set_bar_sort(sibling, true);
            }
        });
        let target = visual(&out, BAR);
        assert_eq!(
            target.values.outcome,
            Outcome::ProducedValuesMatched,
            "{case}: {:?}",
            target.values.reasons
        );
        assert_eq!(visual(&out, TABLE).values.outcome, Outcome::NotProduced);
        assert!(fake.calls.iter().all(|(id, _, _)| id != TABLE));
        assert!(fake.counts.iter().all(|id| id != TABLE));
    }
}

#[test]
fn a_produced_closed_level_is_judged_by_its_own_record() {
    for (case, record, changed) in [
        ("stacked-unread", false, false),
        ("stacked-match", true, false),
        ("closed-match", true, false),
        ("stacked-changed", true, true),
    ] {
        let (out, fake) = closed_sibling(case, |sibling, page| {
            set_bar_sort(sibling, true);
            let query = &mut sibling["query"];
            let value = query["queryState"]["Y"]["projections"][0]["field"].clone();
            query["sortDefinition"]["sort"][0] = json!({"field": value, "direction": "Descending"});
            let visuals = page["visuals"].as_array_mut().unwrap();
            let mut line = visuals
                .iter()
                .find(|v| v["sdkVisualId"] == LINE)
                .unwrap()
                .clone();
            let captured = visuals
                .iter_mut()
                .find(|v| v["sdkVisualId"] == TABLE)
                .unwrap();
            if record {
                line["sdkVisualId"] = json!(TABLE);
                line["kind"] = captured["kind"].clone();
                line["window"]["requested"] = json!({"kind": "Window", "count": 1000});
                if changed {
                    line["rows"][1]["cells"][1] = json!("21");
                }
                *captured = line;
            }
        });
        assert_eq!(
            visual(&out, BAR).values.outcome,
            Outcome::ProducedValuesMatched,
            "{case}: target"
        );
        let closed = visual(&out, TABLE);
        if record {
            let expected = if changed {
                Outcome::ProducedValuesFailed
            } else {
                Outcome::ProducedValuesMatched
            };
            assert_eq!(
                closed.values.outcome, expected,
                "{case}: {:?}",
                closed.values.reasons
            );
        } else {
            assert_eq!(closed.values.reasons, [Reason::UnknownShape], "{case}");
        }
        assert_eq!(
            fake.calls.iter().filter(|(id, _, _)| id == TABLE).count(),
            1,
            "{case}"
        );
        assert_eq!(fake.counts.iter().any(|id| id == TABLE), record, "{case}");
    }
}

#[test]
fn a_treemap_with_an_uncounted_top_window_needs_proof_of_its_groups() {
    let variant = ProjectVariant::new("tile-window");
    edit(&variant.visual(LINE), |v| {
        let body = &mut v["visual"];
        body["visualType"] = json!("treemap");
        let wells = &mut body["query"]["queryState"];
        let group = wells["Category"].take();
        let value = wells["Y"].take();
        *wells = json!({"Group": group, "Values": value});
    });
    let project = variant.open();
    for (changed, complete, expected, reasons) in [
        (false, true, Outcome::ProducedValuesMatched, &[][..]),
        (
            true,
            true,
            Outcome::ProducedValuesFailed,
            &[Reason::Mismatch(G1Class::MeasureValues)][..],
        ),
        (
            false,
            false,
            Outcome::ProducedNotCompared,
            &[Reason::CompletenessUndecided][..],
        ),
    ] {
        let mut doc = capture();
        let entry = &mut doc["pages"][0]["visuals"][2];
        entry["kind"] = json!("treemap");
        // An engine window with no requested count cannot certify itself; use the group count.
        entry["window"]["requested"] = json!({"kind": "Top", "count": null});
        if changed {
            entry["rows"][1]["cells"][1] = json!("21");
        }
        if !complete {
            entry["rows"].as_array_mut().unwrap().truncate(2);
            entry["window"]["shownDetailRows"] = json!(2);
        }
        let mut fake = Fake {
            count: complete.then_some(3),
            ..Default::default()
        };
        let out = compare(&project, &doc, &mut fake);
        let tile = visual(&out, LINE);
        assert_eq!(tile.values.outcome, expected);
        assert_eq!(tile.values.reasons, reasons);
        assert!(fake.counts.iter().any(|id| id == LINE));
    }
}

#[test]
fn an_explicit_sort_on_an_unbound_neighbor_stays_in_the_state_key() {
    for (case, direction) in [
        ("refused-explicit-matching", Some(Direction::Asc)),
        ("refused-explicit-missing", None),
        ("refused-explicit-wrong", Some(Direction::Desc)),
    ] {
        let (out, fake) = closed_sibling(case, |sibling, page| {
            sibling["query"]["queryState"]["Category"]["showAll"] = json!(true);
            set_bar_sort(sibling, false);
            sibling["query"]["sortDefinition"]
                .as_object_mut()
                .unwrap()
                .remove("isDefaultSort");
            let visuals = page["visuals"].as_array_mut().unwrap();
            let column =
                visuals.iter().find(|v| v["sdkVisualId"] == BAR).unwrap()["columns"][0].clone();
            let captured = visuals
                .iter_mut()
                .find(|v| v["sdkVisualId"] == TABLE)
                .unwrap();
            captured["columns"] = json!([column]);
            captured["grainKeys"] = json!([column["id"]]);
            if let Some(direction) = direction {
                let sort = page["state"]["sort"]["value"].as_array_mut().unwrap();
                sort.push(json!({
                    "visualId": TABLE,
                    "keys": [{"columnId": column["id"], "direction": direction}]
                }));
            }
        });
        let target = visual(&out, BAR);
        if matches!(direction, Some(Direction::Asc)) {
            assert_eq!(
                target.values.outcome,
                Outcome::ProducedValuesMatched,
                "{case}: {:?}",
                target.values.reasons
            );
            assert_eq!(visual(&out, TABLE).values.outcome, Outcome::NotProduced);
            assert!(fake.calls.iter().all(|(id, _, _)| id != TABLE));
            assert!(fake.counts.iter().all(|id| id != TABLE));
        } else {
            assert_eq!(target.values.reasons, [Reason::UnsupportedState], "{case}");
        }
    }
}

#[test]
fn a_default_sort_without_window_proof_holds_only_its_unambiguous_chart() {
    for (case, duplicate) in [
        ("produced-default-without-request", false),
        ("ambiguous-default", true),
    ] {
        let variant = ProjectVariant::new(case);
        let bar = variant.visual(BAR);
        edit(&bar, |v| set_bar_sort(&mut v["visual"], true));
        if duplicate {
            let twin = variant.visual("e2000000000000000009");
            fs::create_dir_all(twin.parent().unwrap()).unwrap();
            fs::copy(&bar, twin).unwrap();
        }
        let mut fake = Fake {
            count: Some(3),
            ..Default::default()
        };
        let out = compare(&variant.open(), &capture(), &mut fake);
        let target = visual(&out, BAR);
        assert_eq!(
            target.values.reasons,
            [if duplicate {
                Reason::AmbiguousResult
            } else {
                Reason::CompletenessUndecided
            }],
            "{case}: target: {:?}",
            target.values.reasons
        );
        let neighbour = visual(&out, LINE);
        if duplicate {
            assert_eq!(
                neighbour.values.reasons,
                [Reason::UnsupportedState],
                "{case}: neighbour"
            );
        } else {
            assert_eq!(
                neighbour.values.outcome,
                Outcome::ProducedValuesMatched,
                "{case}: neighbour"
            );
        }
    }
}

#[test]
fn two_active_neighbor_levels_hold_the_page() {
    let (out, _) = closed_sibling("two-active", |sibling, _| {
        sibling["query"]["queryState"]["Category"]["projections"][1]["active"] = json!(true);
    });
    assert_eq!(
        visual(&out, BAR).values.reasons,
        [Reason::UnsupportedState],
        "two-active"
    );
}

#[test]
fn unread_or_drilled_neighbors_hold_the_page() {
    for case in [
        "saved-expansion",
        "switched-level",
        "extra-well",
        "assumed-drill",
        "observed-drill",
    ] {
        let (out, _) = closed_sibling(case, |sibling, page| match case {
            "saved-expansion" => sibling["expansionStates"] = json!([]),
            "switched-level" => {
                let levels = &mut sibling["query"]["queryState"]["Category"]["projections"];
                levels[0]["active"] = json!(false);
                levels[1]["active"] = json!(true);
            }
            "extra-well" => {
                let query = &mut sibling["query"]["queryState"];
                query["Series"] = json!({"projections": [{
                    "field": {"Column": {
                        "Expression": {"SourceRef": {"Entity": "Invented"}}, "Property": "Cohort"
                    }},
                    "queryRef": "Invented.Cohort"
                }]});
            }
            "assumed-drill" => page["state"]["drill"]["basis"] = json!("fromDefinition"),
            _ => page["state"]["drill"]["value"] = json!([{"visualId": TABLE}]),
        });
        assert_eq!(
            visual(&out, BAR).values.reasons,
            [Reason::UnsupportedState],
            "{case}"
        );
    }
}

#[test]
fn import_calculated_partition_uses_the_attested_refresh_epoch() {
    let variant = ProjectVariant::new("calculated-partition-epoch");
    let path = variant
        .0
        .join("Invented.SemanticModel/definition/tables/Invented.tmdl");
    let text = fs::read_to_string(&path).unwrap();
    let (definition, _) = text.split_once("\tpartition").unwrap();
    fs::write(
        &path,
        format!(
            "{definition}\tpartition Invented = calculated\n\t\tmode: import\n\t\tsource = ROW(\"RowKey\", 1, \"Bucket\", 2, \"Cohort\", \"Keep\", \"Amount\", DAY(TODAY()))\n"
        ),
    )
    .unwrap();
    let out = compare(
        &variant.open(),
        &capture(),
        &mut Fake {
            count: Some(3),
            ..Default::default()
        },
    );
    assert_eq!(
        visual(&out, BAR).values.outcome,
        Outcome::ProducedValuesMatched
    );
}

#[test]
fn plain_slicers_can_certify_empty_saved_selection_in_any_mode() {
    for (case, mode, extra) in [
        ("plain-list", "Basic", None),
        ("plain-range", "Between", None),
        ("plain-dropdown", "Dropdown", Some("self-filter")),
        ("plain-empty-filter", "Basic", Some("empty-filter")),
        ("unread-data", "Basic", Some("data")),
        ("unread-selection", "Basic", Some("selection")),
        ("saved-filter", "Basic", Some("filter")),
        ("refused-filter", "Basic", Some("refused-filter")),
        ("observed-selection", "Dropdown", None),
    ] {
        let variant = ProjectVariant::new(case);
        let page: Value =
            serde_json::from_slice(&fs::read(page_json(&variant, PAGE)).unwrap()).unwrap();
        edit(&variant.visual(TABLE), |v| {
            v["visual"] = json!({
                "visualType":"slicer",
                "objects":{"data":[{"properties":{
                    "mode":{"expr":{"Literal":{"Value":format!("'{mode}'")}}}
                }}]}
            });
            let objects = &mut v["visual"]["objects"];
            match extra {
                Some("data") => objects["data"][0]["properties"]["start"] = json!(7),
                Some("selection") => {
                    objects["selection"] = json!([{"properties":{"singleSelect":true}}])
                }
                Some("self-filter") => {
                    objects["general"] = json!([{"properties":{"selfFilterEnabled":{
                        "expr":{"Literal":{"Value":"true"}}
                    }}}]);
                }
                Some(kind @ ("filter" | "empty-filter" | "refused-filter")) => {
                    v["filterConfig"] = page["filterConfig"].clone();
                    let entry = v["filterConfig"]["filters"][0].as_object_mut().unwrap();
                    if kind == "empty-filter" {
                        entry.remove("filter");
                    } else if kind == "refused-filter" {
                        entry.insert(
                            "filter".into(),
                            json!({"Version": 2, "From": [], "Where": []}),
                        );
                    }
                }
                _ => {}
            }
        });
        let mut doc = capture();
        doc["pages"][0]["state"]["sort"]["value"]
            .as_array_mut()
            .unwrap()
            .retain(|sort| sort["visualId"] != json!(TABLE));
        let visuals = doc["pages"][0]["visuals"].as_array_mut().unwrap();
        if case == "saved-filter" {
            *visuals
                .iter_mut()
                .find(|v| v["sdkVisualId"] == TABLE)
                .unwrap() = json!({
                "sdkVisualId": TABLE, "kind": "slicer", "status": "unknownShape",
                "reason": "unknownShape", "columns": [], "grainKeys": [], "rows": [],
                "window": null, "provenance": {
                    "channel": "pageResult", "binding": "none", "observedAt": null
                }
            });
            let filters = doc["pages"][0]["state"]["filters"]["value"]
                .as_array_mut()
                .unwrap();
            let mut saved = filters[0].clone();
            saved["scope"] = json!("visual");
            saved["ownerId"] = json!(TABLE);
            filters.push(saved);
        } else {
            visuals.retain(|visual| visual["sdkVisualId"] != json!(TABLE));
            doc["pages"][0]["sdkVisualCount"] = json!(3);
        }
        if case == "observed-selection" {
            doc["pages"][0]["state"]["slicers"]["value"] = json!(["selected"]);
        }
        rekey(&mut doc);
        let out = compare(
            &variant.open(),
            &doc,
            &mut Fake {
                count: Some(3),
                ..Default::default()
            },
        );
        let bar = visual(&out, BAR);
        if case.starts_with("plain-") {
            assert_eq!(
                bar.values.outcome,
                Outcome::ProducedValuesMatched,
                "{case}: {:?}",
                bar.values.reasons
            );
        } else {
            assert_eq!(bar.values.reasons, [Reason::UnsupportedState], "{case}");
        }
    }
}

#[test]
fn clock_accepts_qna_metadata_but_holds_on_refused_project_parts() {
    const HEAD: &str = "cultureInfo en-US";
    const BODY: &str = "\tlinguisticMetadata =\n\t\t\t{\"intent\":\"invented\"}\n";
    const CHILD: &str = "\t\tcontentType: json\n";
    const TRANSLATION: &str =
        "\ttranslations\n\t\ttable Invented\n\t\t\ttranslatedCaption: Example\n";
    for (case, text, allows) in [
        ("declaration", format!("{HEAD}\n{BODY}{CHILD}"), true),
        (
            "property",
            format!("{HEAD}\n\t/// Invented metadata\n\tlinguisticMetadata = {{}}\n"),
            true,
        ),
        ("translation", format!("{HEAD}\n{TRANSLATION}"), false),
        (
            "mixed",
            format!("{HEAD}\n{BODY}{CHILD}{TRANSLATION}"),
            false,
        ),
        (
            "wrong-child",
            format!("{HEAD}\n{BODY}\t\tother: json\n"),
            false,
        ),
        (
            "invalid-content-type",
            format!("{HEAD}\n{BODY}\t\tcontentType: text\n"),
            false,
        ),
        (
            "extra-child",
            format!("{HEAD}\n{BODY}{CHILD}\t\tother: json\n"),
            false,
        ),
        (
            "duplicate",
            format!("{HEAD}\n{BODY}{CHILD}{BODY}{CHILD}"),
            false,
        ),
        (
            "culture-expression",
            format!("{HEAD} = {{}}\n{BODY}{CHILD}"),
            false,
        ),
        ("second-culture", format!("{HEAD}\n{BODY}{CHILD}"), false),
        ("same-name-twice", format!("{HEAD}\n{BODY}{CHILD}"), false),
        (
            "unread-report-part",
            format!("{HEAD}\n{BODY}{CHILD}"),
            false,
        ),
        ("unread-part", format!("{HEAD}\n{BODY}{CHILD}"), false),
        ("ignored-layout", format!("{HEAD}\n{BODY}{CHILD}"), true),
    ] {
        let variant = ProjectVariant::new(case);
        let cultures = variant.0.join("Invented.SemanticModel/definition/cultures");
        fs::create_dir_all(&cultures).unwrap();
        fs::write(cultures.join("en-US.tmdl"), text).unwrap();
        let second = match case {
            "second-culture" => Some(format!("cultureInfo fr-FR\n{TRANSLATION}")),
            "same-name-twice" => Some(format!("{HEAD}\n{BODY}{CHILD}")),
            _ => None,
        };
        if let Some(second) = second {
            fs::write(cultures.join("fr-FR.tmdl"), second).unwrap();
        }
        if case == "unread-part" {
            fs::write(cultures.join("fr-FR.tmdl"), [0xff]).unwrap();
        } else if case == "unread-report-part" {
            fs::write(variant.0.join("Invented.Report/definition/notes.txt"), "").unwrap();
        } else if case == "ignored-layout" {
            fs::write(cultures.parent().unwrap().join("diagramLayout.json"), "{}").unwrap();
        }
        let out = compare(
            &variant.open(),
            &capture(),
            &mut Fake {
                count: Some(3),
                ..Default::default()
            },
        );
        let bar = visual(&out, BAR);
        if allows {
            assert_eq!(
                bar.values.outcome,
                Outcome::ProducedValuesMatched,
                "{case}: {:?}",
                bar.values.reasons
            );
        } else {
            assert_eq!(bar.values.reasons, [Reason::ClockDependent], "{case}");
        }
    }
}

#[test]
fn wrong_alias_fails_even_with_a_total_or_known_window() {
    let project = project();
    for (windowed, totals) in [(false, true), (true, false)] {
        let mut doc = capture();
        if windowed {
            let bar = &mut doc["pages"][0]["visuals"][1];
            bar["status"] = json!("windowed");
            bar["reason"] = json!("windowed");
        }
        let mut fake = Fake {
            wrong_schema: true,
            totals,
            count: Some(3),
            ..Default::default()
        };
        let out = compare(&project, &doc, &mut fake);
        let bar = visual(&out, BAR);
        assert_eq!(
            bar.values.reasons,
            [Reason::Mismatch(G1Class::ColumnMapping)]
        );
        assert_eq!(bar.values.outcome, Outcome::ProducedValuesFailed);
        assert!(!fake.counts.iter().any(|id| id == BAR));
    }
}

#[test]
fn named_page_without_desktop_size_did_not_produce_its_visuals() {
    let variant = ProjectVariant::new("unproduced-page");
    edit(&page_json(&variant, PAGE), |page| {
        page["width"] = json!("unreadable")
    });
    let mut fake = Fake::default();
    let out = compare(&variant.open(), &capture(), &mut fake);
    let bar = visual(&out, BAR);
    assert_eq!(bar.values.outcome, Outcome::NotProduced);
    assert_eq!(bar.refusal.as_deref(), Some("notProduced"));
    assert!(fake.calls.is_empty());
}

#[test]
fn incompatible_record_type_fails_before_completeness_or_window_hold() {
    let project = project();
    for windowed in [false, true] {
        let mut doc = capture();
        let bar = &mut doc["pages"][0]["visuals"][1];
        bar["columns"][1]["type"] = json!("text");
        if windowed {
            bar["status"] = json!("windowed");
            bar["reason"] = json!("windowed");
        }
        let mut fake = Fake::default();
        let out = compare(&project, &doc, &mut fake);
        assert_eq!(
            visual(&out, BAR).values.outcome,
            Outcome::ProducedValuesFailed,
            "windowed={windowed}"
        );
        assert_eq!(
            visual(&out, BAR).values.reasons,
            [Reason::Mismatch(G1Class::ColumnMapping)]
        );
        assert!(!fake.counts.iter().any(|id| id == BAR));
    }
}

#[test]
fn incompatible_types_hold_two_empty_tables_but_fail_if_either_has_rows() {
    let project = project();
    for (reference_empty, app_empty) in [(true, true), (true, false), (false, true)] {
        let mut doc = capture();
        let bar = &mut doc["pages"][0]["visuals"][1];
        bar["columns"][1]["type"] = json!("text");
        if reference_empty {
            bar["status"] = json!("noData");
            bar["reason"] = json!("bothTablesEmpty");
            bar["rows"] = json!([]);
            bar["window"] = json!({"mode":"complete","offset":0,"shownDetailRows":0,
                "totalDetailRows":0,"sort":null,"requested":null,"basis":"noReduction"});
        }
        let mut fake = Fake {
            empty: app_empty,
            count: Some(0),
            ..Default::default()
        };
        let out = compare(&project, &doc, &mut fake);
        let result = visual(&out, BAR);
        let bar = &result.values;
        if reference_empty && app_empty {
            assert_eq!(bar.outcome, Outcome::ProducedNotCompared);
            assert_eq!(bar.reasons, [Reason::BothTablesEmpty]);
            assert_eq!((bar.reference_rows, bar.candidate_rows), (Some(0), Some(0)));
            assert_eq!(result.full_count, Some(0));
            assert_eq!(result.count_disposition, Some(CountDisposition::Read));
        } else {
            assert_eq!(bar.outcome, Outcome::ProducedValuesFailed);
            assert_eq!(bar.reasons, [Reason::Mismatch(G1Class::ColumnMapping)]);
            assert!(!fake.counts.iter().any(|id| id == BAR));
        }
    }
}

#[test]
fn any_non_import_partition_prevents_clock_certification() {
    let variant = ProjectVariant::new("other-table-storage");
    let model = variant.0.join("Invented.SemanticModel/definition");
    fs::OpenOptions::new()
        .append(true)
        .open(model.join("model.tmdl"))
        .unwrap()
        .write_all(b"\nref table Bridge\n")
        .unwrap();
    for mode in ["directQuery", "dual"] {
        fs::write(model.join("tables/Bridge.tmdl"), format!(
            "table Bridge\n\tcolumn Key\n\t\tdataType: int64\n\t\tsourceColumn: Key\n\tpartition Bridge = m\n\t\tmode: {mode}\n\t\tsource = 1\n"
        )).unwrap();
        let out = compare(
            &variant.open(),
            &capture(),
            &mut Fake {
                count: Some(3),
                ..Default::default()
            },
        );
        assert_eq!(
            visual(&out, BAR).values.reasons,
            [Reason::ClockDependent],
            "{mode}"
        );
    }
}

#[test]
fn unquoted_simple_table_names_are_proved_like_quoted_names() {
    let variant = ProjectVariant::new("measure-spelling");
    let path = variant
        .0
        .join("Invented.SemanticModel/definition/tables/Invented.tmdl");
    let original = fs::read_to_string(&path).unwrap();
    for (spelling, expected) in [
        ("SUM(Invented[Amount])", Outcome::ProducedValuesMatched),
        ("SUM('Invented'[Amount])", Outcome::ProducedValuesMatched),
        (
            "SUM(Invented[Amount]) + TODAY()",
            Outcome::ProducedNotCompared,
        ),
    ] {
        fs::write(&path, original.replace("SUM('Invented'[Amount])", spelling)).unwrap();
        let out = compare(
            &variant.open(),
            &capture(),
            &mut Fake {
                count: Some(3),
                ..Default::default()
            },
        );
        assert_eq!(visual(&out, BAR).values.outcome, expected, "{spelling}");
        if expected == Outcome::ProducedNotCompared {
            assert_eq!(visual(&out, BAR).values.reasons, [Reason::ClockDependent]);
        }
    }
}

#[test]
fn engine_failure_precedes_unproved_state_and_clock() {
    let variant = ProjectVariant::new("engine-clock");
    let path = variant
        .0
        .join("Invented.SemanticModel/definition/tables/Invented.tmdl");
    let text = fs::read_to_string(&path).unwrap().replace(
        "'Amount Total' = SUM('Invented'[Amount])",
        "'Amount Total' = TODAY()",
    );
    fs::write(path, text).unwrap();
    let cap = record(&capture());
    for (project, settings, hold) in [
        (
            project(),
            Settings {
                locale: "",
                ..settings()
            },
            Reason::UnsupportedState,
        ),
        (variant.open(), settings(), Reason::ClockDependent),
    ] {
        let run = |failure| {
            let mut fake = Fake {
                failure,
                wrong_schema: true,
                count: Some(3),
                ..Default::default()
            };
            let report = project.compare(Evidence::Capture(&cap), settings, &mut fake);
            assert!(fake.calls.iter().any(|(id, _, _)| id == BAR));
            visual(&report, BAR).values.reasons.clone()
        };
        assert_eq!(run(Some(QueryFailure::Refused)), [Reason::AppQueryRefused]);
        assert_eq!(run(None), [hold]);
        for (evidence, reason) in [
            (Evidence::Missing, Reason::NoRecord),
            (Evidence::Invalid, Reason::CaptureFailed),
        ] {
            let mut fake = Fake {
                count: Some(3),
                ..Default::default()
            };
            let out = project.compare(evidence, settings, &mut fake);
            assert_eq!(visual(&out, BAR).values.reasons, [reason], "{hold:?}");
            assert!(fake.calls.iter().any(|(id, _, _)| id == BAR));
            assert!(fake.counts.is_empty());
        }
    }
}

#[test]
fn capture_identity_precedes_mapping_but_not_verified_engine_failure() {
    let project = project();
    for (part, key, wrong) in [
        ("report", "id", "invented.Report"),
        (
            "report",
            "revision",
            "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc",
        ),
        ("model", "id", "invented.SemanticModel"),
        (
            "model",
            "revision",
            "dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd",
        ),
        ("model", "dataEpoch", "another-invented-epoch"),
    ] {
        let mut doc = capture();
        doc[part][key] = json!(wrong);
        let mut fake = Fake {
            wrong_schema: true,
            count: Some(3),
            ..Default::default()
        };
        let result = compare(&project, &doc, &mut fake);
        assert_eq!(
            visual(&result, BAR).values.reasons,
            [Reason::RevisionMismatch],
            "{part}.{key}"
        );
        assert!(fake.counts.is_empty());
        fake.failure = Some(QueryFailure::Refused);
        assert_eq!(
            visual(&compare(&project, &doc, &mut fake), BAR)
                .values
                .reasons,
            [Reason::AppQueryRefused]
        );
    }
}

#[test]
fn revision_checked_before_app_and_after_count() {
    let project = project();
    let doc = capture();
    let cap = record(&doc);
    let mut fake = Fake {
        count: Some(3),
        ..Default::default()
    };
    for (revision, reason) in [
        (Revision::Mismatch, Reason::RevisionMismatch),
        (Revision::Unpublished, Reason::UnpublishedRevision),
    ] {
        fake.calls.clear();
        fake.counts.clear();
        let stale = Settings {
            revision,
            ..settings()
        };
        let out = project.compare(Evidence::Capture(&cap), stale, &mut fake);
        assert_eq!(visual(&out, BAR).values.reasons, [reason]);
        assert!(fake.calls.is_empty());
        fake.count_revision = Some(revision);
        let out = compare(&project, &doc, &mut fake);
        assert!(fake.counts.iter().any(|id| id == BAR));
        assert_eq!(visual(&out, BAR).values.reasons, [reason]);
        assert_eq!(
            visual(&out, BAR).count_disposition,
            Some(CountDisposition::Unverified(revision))
        );
    }
}

#[test]
fn no_data_without_columns_uses_empty_result_rules() {
    let project = project();
    let mut doc = capture();
    let bar = &mut doc["pages"][0]["visuals"][1];
    bar["columns"] = json!([]);
    bar["grainKeys"] = json!([]);
    bar["status"] = json!("noData");
    bar["reason"] = json!("bothTablesEmpty");
    bar["rows"] = json!([]);
    bar["window"] = json!({"mode":"complete","offset":0,"shownDetailRows":0,
        "totalDetailRows":0,"sort":null,"requested":null,"basis":"noReduction"});
    let mut fake = Fake {
        count: Some(0),
        empty: true,
        ..Default::default()
    };
    let out = compare(&project, &doc, &mut fake);
    assert_eq!(visual(&out, BAR).values.reasons, [Reason::BothTablesEmpty]);
    fake.empty = false;
    let out = compare(&project, &doc, &mut fake);
    assert_eq!(
        visual(&out, BAR).values.reasons,
        [Reason::Mismatch(G1Class::RowCount)]
    );
    fake.count = Some(3);
    let out = compare(&project, &doc, &mut fake);
    assert_eq!(
        visual(&out, BAR).values.reasons,
        [Reason::CompletenessUndecided]
    );
    fake.count = None;
    let out = compare(&project, &doc, &mut fake);
    assert_eq!(
        visual(&out, BAR).values.reasons,
        [Reason::CompletenessUndecided]
    );
    let cap = record(&doc);
    let out = project.compare(
        Evidence::Capture(&cap),
        Settings {
            no_reduction: &[(PAGE, BAR)],
            ..settings()
        },
        &mut fake,
    );
    assert_eq!(
        visual(&out, BAR).values.reasons,
        [Reason::Mismatch(G1Class::RowCount)]
    );
    assert_eq!(
        visual(&out, BAR).values.outcome,
        Outcome::ProducedValuesFailed
    );
}

#[test]
fn all_window_diagnostics_stay_out_of_outcomes() {
    let variant = ProjectVariant::new("windows-integrated");
    edit(&variant.visual(BAR), |v| {
        v["visual"]["query"]["sortDefinition"] = json!({
            "sort":[{"field":{"Column":{"Expression":{"SourceRef":{"Entity":"Invented"}},"Property":"Bucket"}},"direction":"Ascending"}],
            "isDefaultSort":false
        });
    });
    let project = variant.open();
    let mut doc = capture();
    let column_id = projection_id("Invented", "Bucket", Projection::Group);
    let sort = json!([{"columnId":column_id,"direction":"asc"}]);
    doc["pages"][0]["state"]["sort"]["value"]
        .as_array_mut()
        .unwrap()
        .push(json!({"visualId":BAR,"keys":sort}));
    rekey(&mut doc);
    let bar = &mut doc["pages"][0]["visuals"][1];
    bar["status"] = json!("windowed");
    bar["reason"] = json!("windowed");
    bar["rows"].as_array_mut().unwrap().truncate(2);
    bar["window"] = json!({"mode":"prefix","offset":0,"shownDetailRows":2,
        "totalDetailRows":3,"sort":sort,"requested":null,"basis":null});
    let mut fake = Fake {
        count: Some(3),
        order: vec![SortKey {
            column_id,
            direction: Direction::Asc,
        }],
        ..Default::default()
    };
    let check = |doc: &Value, fake: &mut Fake, window| {
        let out = compare(&project, doc, fake);
        assert_eq!(visual(&out, BAR).window, window);
        assert_eq!(visual(&out, BAR).values.reasons, [Reason::Windowed]);
        assert_eq!(out.pages[0].outcome, RollUp::PartiallyCompared);
        assert_eq!(out.outcome, RollUp::PartiallyCompared);
    };
    let explicit_order = std::mem::take(&mut fake.order);
    check(&doc, &mut fake, WindowCheck::NotCompared);
    assert!(!fake.counts.iter().any(|id| id == BAR));
    fake.order = explicit_order;
    check(&doc, &mut fake, WindowCheck::Matched);
    let out = compare(&project, &doc, &mut fake);
    assert_eq!(visual(&out, BAR).full_count, Some(3));
    fake.count_revision = Some(Revision::Mismatch);
    let out = compare(&project, &doc, &mut fake);
    assert_eq!(
        visual(&out, BAR).values.outcome,
        Outcome::ProducedNotCompared
    );
    assert_eq!(visual(&out, BAR).values.reasons, [Reason::RevisionMismatch]);
    assert_eq!(visual(&out, BAR).window, WindowCheck::NotCompared);
    assert_eq!(visual(&out, BAR).full_count, None);
    fake.count_revision = None;
    let mut unread = doc.clone();
    unread["pages"][0]["visuals"][1]["columns"][1]["type"] = json!("unread");
    check(&unread, &mut fake, WindowCheck::NotCompared);
    fake.changed_value = true;
    check(&doc, &mut fake, WindowCheck::Mismatched);
    fake.count = Some(2);
    check(&doc, &mut fake, WindowCheck::NotCompared);
    fake.count = Some(2);
    fake.budget_rows = true;
    fake.extra = true;
    let bar = &mut doc["pages"][0]["visuals"][1];
    bar["columns"][1]["type"] = json!("decimal4");
    let template = bar["rows"][0].clone();
    bar["rows"] = repeated_keys(&template);
    bar["window"]["shownDetailRows"] = json!(401);
    bar["window"]["totalDetailRows"] = json!(402);
    check(
        &doc,
        &mut fake,
        WindowCheck::NotComparedFor(Reason::MatchingUndecided),
    );
}

#[test]
fn rollup_keeps_missing_empty_pages_and_prefers_failure() {
    let variant = ProjectVariant::new("rollup");
    edit(&variant.visual(TABLE), |v| v["isHidden"] = json!(true));
    let second = "invented-second-page";
    let path = page_json(&variant, second);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::copy(page_json(&variant, PAGE), &path).unwrap();
    edit(&path, |page| page["name"] = json!(second));
    let project = variant.open();
    let mut doc = capture();
    let mut fake = Fake {
        count: Some(3),
        ..Default::default()
    };
    let out = compare(&project, &doc, &mut fake);
    assert!(
        out.pages
            .iter()
            .any(|p| p.id == second && p.missing && p.visuals.is_empty())
    );
    assert_eq!(
        out.pages.iter().find(|p| p.id == PAGE).unwrap().outcome,
        RollUp::Matched
    );
    assert_eq!(out.outcome, RollUp::Matched);

    fs::remove_file(&path).unwrap();
    let out = compare(&variant.open(), &doc, &mut fake);
    assert!(
        out.pages
            .iter()
            .any(|p| p.id.is_empty() && p.visuals.is_empty())
    );
    assert!(out.extra_pages.is_empty());
    assert_eq!(
        out.pages.iter().find(|p| p.id == PAGE).unwrap().outcome,
        RollUp::Matched
    );
    assert_eq!(out.outcome, RollUp::PartiallyCompared);

    let mut group_records = doc.clone();
    for kind in ["group", "visualGroup"] {
        let mut group = group_records["pages"][0]["visuals"][0].clone();
        group["kind"] = json!(kind);
        group["sdkVisualId"] = json!(format!("invented-{kind}"));
        group_records["pages"][0]["visuals"]
            .as_array_mut()
            .unwrap()
            .push(group);
    }
    group_records["pages"][0]["sdkVisualCount"] = json!(6);
    let out = compare(&project, &group_records, &mut fake);
    assert!(out.pages[0].extra_visuals.is_empty());
    assert_eq!(out.outcome, RollUp::Matched);
    let mut extra = doc.clone();
    let mut copied = extra["pages"][0]["visuals"][0].clone();
    copied["sdkVisualId"] = json!("invented-extra-visual");
    extra["pages"][0]["visuals"]
        .as_array_mut()
        .unwrap()
        .push(copied);
    extra["pages"][0]["sdkVisualCount"] = json!(5);
    let out = compare(&project, &extra, &mut fake);
    assert_eq!(out.pages[0].extra_visuals, ["invented-extra-visual"]);
    assert_eq!(out.pages[0].outcome, RollUp::PartiallyCompared);
    assert_eq!(out.outcome, RollUp::PartiallyCompared);
    let mut extra = doc.clone();
    let mut copied = extra["pages"][0].clone();
    copied["pageId"] = json!("invented-extra-page");
    copied["state"]["filters"]["value"][0]["ownerId"] = json!("invented-extra-page");
    let state: State = serde_json::from_value(copied["state"].clone()).unwrap();
    copied["stateKey"] = json!(state.key().unwrap());
    extra["pages"].as_array_mut().unwrap().push(copied);
    let out = compare(&project, &extra, &mut fake);
    assert_eq!(out.extra_pages, ["invented-extra-page"]);
    assert_eq!(out.pages[0].outcome, RollUp::Matched);
    assert_eq!(out.outcome, RollUp::PartiallyCompared);
    doc["pages"][0]["visuals"]
        .as_array_mut()
        .unwrap()
        .retain(|v| v["sdkVisualId"] != json!(LINE));
    doc["pages"][0]["sdkVisualCount"] = json!(3);
    let out = compare(&project, &doc, &mut fake);
    assert_eq!(visual(&out, LINE).values.reasons, [Reason::NoRecord]);
    assert_eq!(out.pages[0].outcome, RollUp::PartiallyCompared);
    assert_eq!(out.outcome, RollUp::PartiallyCompared);
    fake.changed_value = true;
    let out = compare(&project, &doc, &mut fake);
    assert_eq!(out.pages[0].outcome, RollUp::Failed);
    assert_eq!(out.outcome, RollUp::Failed);
}

#[test]
fn producer_placeholder_label_pins_refusal_code() {
    let produced = rfm_powerbi::produce::open(fixture(), Entry::Project).unwrap();
    let label = produced
        .app_input
        .dashboards
        .iter()
        .flat_map(|d| &d.zones)
        .find_map(|zone| {
            if zone.zone.segments().nth(1).as_deref() != Some(TABLE) {
                return None;
            }
            match &zone.content {
                rfm_ir::app::ZoneRender::Placeholder { label, .. } => Some(label),
                _ => None,
            }
        })
        .unwrap();
    let (code, _) = label.split_once(": ").unwrap();
    assert_eq!(code, "typeNotMapped");
    let out = compare(&project(), &capture(), &mut Fake::default());
    assert_eq!(visual(&out, TABLE).refusal.as_deref(), Some(code));
}

#[test]
fn repeated_line_projection_holds_instead_of_failing_values() {
    let variant = ProjectVariant::new("duplicate-projection");
    edit(&variant.visual(LINE), |v| {
        let query = &mut v["visual"]["query"]["queryState"];
        query["Series"] = query["Category"].clone();
    });
    let mut fake = Fake::default();
    let mut boundary = |request: AppRequest<'_>| {
        if request.visual() == LINE {
            Reply {
                revision: Revision::Verified,
                result: Ok(TypedResult {
                    columns: vec![
                        column("[group0]", NativeType::I64),
                        column("[group1]", NativeType::I64),
                        column("[value0]", NativeType::F64),
                    ],
                    rows: vec![],
                }),
            }
        } else {
            fake.app(request)
        }
    };
    struct Boundary<'a>(&'a mut dyn FnMut(AppRequest<'_>) -> Reply);
    impl QueryBoundary for Boundary<'_> {
        fn app(&mut self, r: AppRequest<'_>) -> Reply {
            (self.0)(r)
        }
        fn count(&mut self, _: CountPlan<'_>) -> Reply {
            Reply {
                revision: Revision::Verified,
                result: Err(QueryFailure::NotRun),
            }
        }
    }
    let cap = record(&capture());
    let out = variant.open().compare(
        Evidence::Capture(&cap),
        settings(),
        &mut Boundary(&mut boundary),
    );
    assert_eq!(visual(&out, LINE).values.reasons, [Reason::AmbiguousResult]);
    assert_eq!(
        visual(&out, LINE).values.outcome,
        Outcome::ProducedNotCompared
    );
}

#[test]
fn native_guard_reasons_are_distinct() {
    let columns = || {
        vec![
            column("key", NativeType::Text),
            column("m", NativeType::F64),
        ]
    };
    let binding = [binding("key", "K", "group"), binding("m", "M", "measure")];
    let reason = |columns, rows| project_result(&binding, TypedResult { columns, rows }).err();
    assert_eq!(
        reason(
            vec![
                column("key", NativeType::Text),
                column("key", NativeType::Text)
            ],
            vec![]
        ),
        Some(Reason::Mismatch(G1Class::ColumnMapping))
    );
    assert_eq!(
        reason(
            vec![
                column("key", NativeType::Unread),
                column("m", NativeType::F64)
            ],
            vec![]
        ),
        Some(Reason::UnsupportedType)
    );
    assert_eq!(
        reason(
            columns(),
            vec![ResultRow {
                band: Band::Detail,
                cells: vec![Atom::Text("x".into()), Atom::Real(f64::INFINITY)]
            }]
        ),
        Some(Reason::UnsupportedType)
    );
    let rows = (0..=20_000)
        .map(|_| ResultRow {
            band: Band::Detail,
            cells: vec![Atom::Text("x".into()), Atom::Real(1.)],
        })
        .collect();
    assert_eq!(reason(columns(), rows), Some(Reason::CompletenessUndecided));
    let out = compare(
        &project(),
        &capture(),
        &mut Fake {
            totals: true,
            ..Default::default()
        },
    );
    assert_eq!(visual(&out, BAR).values.reasons, [Reason::UnknownShape]);
}

#[test]
fn trivial_and_undecided_survive_as_verdict() {
    let project = project();
    let mut doc = capture();
    let bar = &mut doc["pages"][0]["visuals"][1];
    for row in bar["rows"].as_array_mut().unwrap() {
        row["cells"][1] = Value::Null;
    }
    let mut fake = Fake {
        blank: true,
        count: Some(0),
        ..Default::default()
    };
    let report = compare(&project, &doc, &mut fake);
    let bar = &visual(&report, BAR).values;
    assert!(bar.trivial);
    assert_eq!(bar.outcome, Outcome::ProducedValuesMatched);
    let bar = &mut doc["pages"][0]["visuals"][1];
    bar["columns"][1]["type"] = json!("decimal4");
    let template = bar["rows"][0].clone();
    bar["rows"] = repeated_keys(&template);
    bar["window"]["shownDetailRows"] = json!(401);
    fake.blank = false;
    fake.budget_rows = true;
    fake.count = Some(1);
    let out = compare(&project, &doc, &mut fake);
    assert_eq!(
        visual(&out, BAR).values.reasons,
        [Reason::MatchingUndecided]
    );
}

fn repeated_keys(template: &Value) -> Value {
    // At one repeated key, 401² candidate pairs exceed the 160,000 matching budget.
    json!(
        (0..401)
            .map(|i| {
                let mut row = template.clone();
                row["cells"] = json!(["0", (i * 10_000).to_string()]);
                row
            })
            .collect::<Vec<_>>()
    )
}
