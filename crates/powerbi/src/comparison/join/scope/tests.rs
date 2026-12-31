use super::*;
use crate::{
    Limits,
    budget::Budget,
    inventory::{
        AdvancedSlicer, Bookmark, Disposition, FieldKind, Measure, ModelContext, ModelContextKind,
        ModelMeasure, PageBinding, Predicate, Scalar, SlicerSelection, SyncGroup,
    },
};
use rfm_ir::{
    app::{
        AppAction, AppFusedQuery, AppParameter, AppQueryModule, AppSelection, Blocker, Construct,
    },
    plan::ModuleStatus,
};

const BAR: &str = "e2000000000000000002";
const LINE: &str = "e2000000000000000003";

#[test]
fn changed_definition_between_reads_refuses_project() {
    use rfm_testkit::powerbi::{REPORT, cli_page};
    use std::fs;

    let project = cli_page();
    let path = project.root().join(REPORT);
    let original = fs::read(&path).unwrap();
    let answer = ComparisonProject::open_checked(project.root(), Entry::Project, || {
        let mut changed = original.clone();
        changed.push(b'\n');
        fs::write(&path, changed).unwrap();
    });
    assert_ne!(fs::read(path).unwrap(), original);
    assert!(
        matches!(answer, Err(OpenError::ProjectChanged)),
        "a file changed after production must return ProjectChanged"
    );
}

fn project() -> ComparisonProject {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/invented_comparison");
    ComparisonProject::open(&path, Entry::Project).unwrap()
}

fn settings() -> Settings<'static> {
    Settings {
        report_id: "Invented.Report",
        report_revision: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        model_id: "Invented.SemanticModel",
        model_revision: "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
        data_epoch: "invented-fixture-no-live-refresh",
        locale: "en-US",
        viewport: [1280, 720],
        security_context: "invented-fixture-owner",
        revision: Revision::Verified,
        no_reduction: &[],
    }
}

#[derive(Default)]
struct Requests(Vec<String>);

impl QueryBoundary for Requests {
    fn app(&mut self, r: AppRequest<'_>) -> Reply {
        self.0.push(r.visual().into());
        Reply {
            revision: Revision::Verified,
            result: Err(QueryFailure::NotRun),
        }
    }
    fn count(&mut self, _: CountPlan<'_>) -> Reply {
        panic!("no result to count")
    }
}

fn bar_reason(project: &ComparisonProject, query: &mut Requests) -> Vec<Reason> {
    let out = project.compare(Evidence::Missing, settings(), query);
    out.pages[0]
        .visuals
        .iter()
        .find(|v| v.id == BAR)
        .unwrap()
        .values
        .reasons
        .clone()
}

#[test]
fn expected_key_and_page_filter_clock_work_are_reused_by_all_bound_visuals() {
    let project = project();
    let capture = Capture::parse(include_bytes!(
        "../../../../tests/fixtures/invented_comparison/capture.json"
    ))
    .unwrap();
    let mut query = Requests::default();
    state::WORK.set((0, 0));
    let report = project.compare(Evidence::Capture(&capture), settings(), &mut query);
    assert_eq!(query.0.len(), 3);
    assert_eq!(state::WORK.get(), (1, 1));
    assert_eq!(
        report.pages[0]
            .visuals
            .iter()
            .find(|v| v.id == BAR)
            .unwrap()
            .values
            .reasons,
        [Reason::QueryNotRun]
    );
}

#[test]
fn hidden_tooltip_and_hidden_parent_are_not_data_scope() {
    let budget = Budget::new(Limits::default());
    for (case, expected) in [
        ("hidden-page", Exclusion::Hidden),
        ("tooltip", Exclusion::Tooltip),
        ("hidden-parent", Exclusion::Hidden),
    ] {
        let mut project = project();
        let page = project.inventory.pages.get_mut(0).unwrap();
        match case {
            "hidden-page" => page.visibility = Some(budget.text("HiddenInViewMode").unwrap()),
            "tooltip" => page.kind = Some(budget.text("Tooltip").unwrap()),
            _ => {
                let parent = page.visuals.get_mut(0).unwrap();
                parent.is_group = true;
                parent.hidden = Some(true);
                let name = parent.name.clone();
                let child = page
                    .visuals
                    .iter_mut()
                    .find(|v| v.name.as_deref() == Some(BAR))
                    .unwrap();
                child.parent = name;
            }
        }
        let out = project.compare(Evidence::Missing, settings(), &mut Requests::default());
        assert!(
            out.pages[0].excluded.contains(&(BAR.into(), expected)),
            "{case}"
        );
    }
}

#[test]
fn group_walk_stops_before_looking_up_a_repeated_ancestor() {
    let budget = Budget::new(Limits::default());
    let mut project = project();
    let page = project.inventory.pages.get_mut(0).unwrap();
    page.visuals.get_mut(0).unwrap().parent = Some(budget.text("second").unwrap());
    page.visuals.get_mut(1).unwrap().parent = Some(budget.text("first").unwrap());
    let mut reads = vec![];
    assert!(!hidden_ancestor(Some("first"), |id| {
        reads.push(id);
        match id {
            "first" => page.visuals.first(),
            "second" => page.visuals.get(1),
            _ => None,
        }
    }));
    assert_eq!(reads, ["first", "second"]);
}

#[test]
fn duplicate_page_names_are_not_a_query_binding() {
    let mut project = project();
    let second = ComparisonProject::open(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/invented_comparison"),
        Entry::Project,
    )
    .unwrap()
    .inventory
    .pages
    .pop()
    .unwrap();
    Budget::new(Limits::default())
        .list_push(&mut project.inventory.pages, second)
        .unwrap();
    let mut query = Requests::default();
    let report = project.compare(Evidence::Missing, settings(), &mut query);
    assert!(report.pages.iter().all(|page| page.ambiguous));
    assert!(report.pages.iter().all(|page| {
        page.visuals
            .iter()
            .all(|v| v.values.reasons == [Reason::AmbiguousResult])
    }));
    assert!(query.0.is_empty());
}

#[test]
fn each_app_binding_cross_check_refuses_an_inconsistent_emission() {
    let budget = Budget::new(Limits::default());
    for (case, expected) in [
        ("missing-dashboard", Reason::Unbound),
        ("dashboard", Reason::AmbiguousResult),
        ("missing-zone", Reason::Unbound),
        ("zone", Reason::AmbiguousResult),
        ("missing-sheet", Reason::Unbound),
        ("duplicate-sheet", Reason::AmbiguousResult),
        ("missing-module", Reason::Unbound),
        ("duplicate-module", Reason::AmbiguousResult),
        ("frame", Reason::Unbound),
        ("zone-sheet", Reason::Unbound),
        ("type", Reason::Unbound),
        ("sheet-query", Reason::Unbound),
        ("module-sheet", Reason::Unbound),
        ("blocker", Reason::Unbound),
        ("module", Reason::UnsupportedState),
        ("remainder", Reason::UnsupportedState),
        ("missing-dax", Reason::UnsupportedState),
        ("empty-dax", Reason::UnsupportedState),
        ("alias", Reason::Unbound),
    ] {
        let mut project = project();
        let page = project.inventory.pages.get_mut(0).unwrap();
        let page_id = page.name.as_deref().unwrap();
        let source = page
            .visuals
            .iter_mut()
            .find(|v| v.name.as_deref() == Some(BAR))
            .unwrap();
        let binding = project.production.bindings.lookup(page_id, BAR).unwrap();
        let app = &mut project.production.app_input;
        let line = project
            .production
            .bindings
            .lookup(page_id, "e2000000000000000003")
            .unwrap();
        let other_sheet = app.sheets.iter().find(|s| s.id == line.sheet).unwrap();
        let other_query = other_sheet.query.clone();
        let other_id = other_sheet.id.clone();
        let sheet = app
            .sheets
            .iter_mut()
            .find(|s| s.id == binding.sheet)
            .unwrap();
        let module = app
            .queries
            .iter_mut()
            .find(|q| q.name == binding.query)
            .unwrap();
        let dash = &mut app.dashboards[0];
        let index = dash
            .zones
            .iter()
            .position(|v| v.zone.segments().nth(1).as_deref() == Some(BAR))
            .unwrap();
        match case {
            "missing-dashboard" => app.dashboards.clear(),
            "dashboard" => {
                let duplicate = dash.clone();
                app.dashboards.push(duplicate);
            }
            "missing-zone" => {
                dash.zones.remove(index);
            }
            "zone" => dash.zones.push(dash.zones[index].clone()),
            "missing-sheet" => app.sheets.retain(|s| s.id != binding.sheet),
            "duplicate-sheet" => {
                let duplicate = sheet.clone();
                app.sheets.push(duplicate);
            }
            "missing-module" => app.queries.retain(|q| q.name != binding.query),
            "duplicate-module" => {
                let duplicate = module.clone();
                app.queries.push(duplicate);
            }
            "frame" => dash.zones[index].content = ZoneRender::Frame,
            "zone-sheet" => {
                let ZoneRender::Sheet { sheet, .. } = &mut dash.zones[index].content else {
                    panic!("expected a sheet")
                };
                *sheet = other_id;
            }
            "type" => source.visual_type = Some(budget.text("lineChart").unwrap()),
            "sheet-query" => {
                sheet.query = other_query.clone();
                // Give that same-shape module the right sheet so only its name is wrong.
                app.queries
                    .iter_mut()
                    .find(|q| q.name == other_query)
                    .unwrap()
                    .sheet = binding.sheet.clone();
            }
            "module-sheet" => module.sheet = other_id,
            "blocker" => sheet.blockers.push(Blocker {
                construct: Construct::Mark,
                detail: "Invented".into(),
            }),
            "module" => {
                module.module = Some(AppQueryModule {
                    status: ModuleStatus::Complete,
                    inputs: vec![],
                    variants: vec![],
                })
            }
            "remainder" => module.remainder = Some("Invented".into()),
            "missing-dax" => module.dax = None,
            "empty-dax" => module.dax = Some(String::new()),
            _ => module.fields[0].column = "[other]".into(),
        }
        let mut query = Requests::default();
        assert_eq!(bar_reason(&project, &mut query), [expected], "{case}");
        assert!(!query.0.iter().any(|id| id == BAR), "{case}");
    }
}

#[test]
fn bare_placeholder_label_retains_the_original_code() {
    let mut project = project();
    let zone = project.production.app_input.dashboards[0]
        .zones
        .iter_mut()
        .find_map(|zone| match &mut zone.content {
            ZoneRender::Placeholder { label, .. } => Some(label),
            _ => None,
        })
        .unwrap();
    *zone = "inventedCode".into();
    let out = project.compare(Evidence::Missing, settings(), &mut Requests::default());
    assert!(
        out.pages[0]
            .visuals
            .iter()
            .any(|v| v.refusal.as_deref() == Some("inventedCode"))
    );
}

#[test]
fn local_revision_and_unnamed_scope_hold_without_a_query() {
    for case in ["unpublished", "unnamed-page", "unnamed-visual"] {
        let mut project = project();
        let page = project.inventory.pages.get_mut(0).unwrap();
        match case {
            "unpublished" => project.inventory.counts.unpublished_revision_files = 1,
            "unnamed-page" => page.name = None,
            _ => {
                page.visuals
                    .iter_mut()
                    .find(|v| v.name.as_deref() == Some(BAR))
                    .unwrap()
                    .name = None
            }
        }
        let mut query = Requests::default();
        let out = project.compare(Evidence::Missing, settings(), &mut query);
        assert!(!query.0.iter().any(|id| id == BAR));
        match case {
            "unpublished" => assert_eq!(
                out.pages[0]
                    .visuals
                    .iter()
                    .find(|v| v.id == BAR)
                    .unwrap()
                    .values
                    .reasons,
                [Reason::UnpublishedRevision]
            ),
            "unnamed-page" => {
                assert!(out.pages[0].id.is_empty());
                assert!(
                    out.pages[0]
                        .visuals
                        .iter()
                        .all(|v| v.values.reasons == [Reason::Unbound])
                );
            }
            _ => assert_eq!(
                out.pages[0]
                    .visuals
                    .iter()
                    .find(|v| v.id.is_empty())
                    .unwrap()
                    .values
                    .reasons,
                [Reason::Unbound]
            ),
        }
    }
}

#[test]
fn changed_local_project_is_not_opened_for_comparison() {
    let key = "1234567890123456";
    assert!(matches!(
        ComparisonProject::check_project(key, "power-bi-000000000000", || Ok(true)),
        Err(OpenError::ProjectChanged)
    ));
    assert!(matches!(
        ComparisonProject::check_project(key, "power-bi-123456789012", || Ok(false)),
        Err(OpenError::ProjectChanged)
    ));
}

fn page_binding(budget: &Budget, kind: &str) -> PageBinding {
    PageBinding {
        name: budget.text("Invented").unwrap(),
        kind: budget.text(kind).unwrap(),
        reference_scope: None,
        accepts_filter_context: None,
        parameters: Default::default(),
    }
}

#[test]
fn tooltip_binding_and_non_data_kinds_are_named_exclusions() {
    let budget = Budget::new(Limits::default());
    for kind in [
        "Tooltip",
        "image",
        "textbox",
        "pageNavigator",
        "bookmarkNavigator",
        "actionButton",
        "slicer",
        "advancedSlicerVisual",
    ] {
        let mut project = project();
        let page = project.inventory.pages.get_mut(0).unwrap();
        let expected = if kind == "Tooltip" {
            page.binding = Some(page_binding(&budget, kind));
            Exclusion::Tooltip
        } else {
            page.visuals
                .iter_mut()
                .find(|v| v.name.as_deref() == Some(BAR))
                .unwrap()
                .visual_type = Some(budget.text(kind).unwrap());
            Exclusion::NonData
        };
        let out = project.compare(Evidence::Missing, settings(), &mut Requests::default());
        assert!(
            out.pages[0].excluded.contains(&(BAR.into(), expected)),
            "{kind}"
        );
    }
}

#[test]
fn sync_and_advanced_slicer_each_block_expected_state() {
    let budget = Budget::new(Limits::default());
    for advanced in [false, true] {
        let mut project = project();
        let inv = &mut project.inventory;
        assert!(
            state::expected(inv, &inv.pages[0], &project.production.bindings, settings()).is_some()
        );
        let visual = inv.pages.get_mut(0).unwrap().visuals.get_mut(0).unwrap();
        if advanced {
            visual.advanced_slicer = Some(AdvancedSlicer {
                sync: None,
                has_selection: Some(false),
            });
        } else {
            visual.sync = Some(SyncGroup {
                name: budget.text("Invented").unwrap(),
                field_changes: None,
                filter_changes: Some(true),
            });
        }
        assert!(
            state::expected(inv, &inv.pages[0], &project.production.bindings, settings()).is_none(),
            "advanced={advanced}"
        );
    }
}

#[test]
fn clock_checks_cover_filters_model_storage_and_measure_reach() {
    let b = Budget::new(Limits::default());
    for case in [
        "filter",
        "unread-table",
        "empty-partitions",
        "calculation-group",
        "field-parameter",
        "extension",
        "duplicate-measure",
        "depth",
    ] {
        let mut project = project();
        let inv = &mut project.inventory;
        let page = &inv.pages[0];
        let binding = project
            .production
            .bindings
            .lookup(page.name.as_deref().unwrap(), BAR)
            .unwrap();
        let expected =
            state::expected(inv, page, &project.production.bindings, settings()).unwrap();
        assert!(
            state::PageClock::new(inv, &expected.state)
                .unwrap()
                .allows(binding)
        );
        let table = inv.model.as_mut().unwrap().tables.get_mut(0).unwrap();
        match case {
            "filter" => {
                table
                    .columns
                    .iter_mut()
                    .find(|c| c.name.as_str() == "Cohort")
                    .unwrap()
                    .expression = Some(b.text("FORMAT(TODAY(), \"d\")").unwrap())
            }
            "unread-table" => table.status.read = false,
            "empty-partitions" => table.partitions = Default::default(),
            "calculation-group" => table.calculation_group = true,
            "field-parameter" => {
                table
                    .columns
                    .iter_mut()
                    .find(|c| c.name.as_str() == "Bucket")
                    .unwrap()
                    .field_parameter = true
            }
            "extension" => b
                .list_push(
                    &mut inv.extensions,
                    Measure {
                        extension: b.text("Invented").unwrap(),
                        entity: b.text("Invented").unwrap(),
                        name: b.text("Extra").unwrap(),
                        data_type: b.text("double").unwrap(),
                        expression: b.text("1").unwrap(),
                        format: None,
                        hidden: None,
                    },
                )
                .unwrap(),
            "duplicate-measure" => {
                table
                    .measures
                    .iter_mut()
                    .find(|m| m.name.as_str() == "Amount Total")
                    .unwrap()
                    .expression = Some(b.text("[Amount Parentheses]").unwrap());
                table
                    .measures
                    .iter_mut()
                    .find(|m| m.name.as_str() == "Amount Percent")
                    .unwrap()
                    .name = b.text("Amount Parentheses").unwrap();
            }
            _ => {
                table
                    .measures
                    .iter_mut()
                    .find(|m| m.name.as_str() == "Amount Total")
                    .unwrap()
                    .expression = Some(b.text("[M1]").unwrap());
                for i in 1..=64 {
                    let expression = if i == 64 {
                        "SUM('Invented'[Amount])".into()
                    } else {
                        format!("[M{}]", i + 1)
                    };
                    b.list_push(
                        &mut table.measures,
                        ModelMeasure {
                            status: Disposition {
                                read: true,
                                refused_by: None,
                                position: table.status.position.clone(),
                            },
                            name: b.text(&format!("M{i}")).unwrap(),
                            expression: Some(b.text(&expression).unwrap()),
                            data_type: None,
                            hidden: None,
                            format_string: None,
                            has_dynamic_format: false,
                        },
                    )
                    .unwrap();
                }
            }
        }
        assert!(
            !state::PageClock::new(inv, &expected.state).is_some_and(|clock| clock.allows(binding)),
            "{case}"
        );
    }
}

#[test]
fn page_binding_filter_blockers_and_unread_slicer_prevent_expected_state() {
    let b = Budget::new(Limits::default());
    for case in [
        "page-binding",
        "report-blocker",
        "page-blocker",
        "visual-blocker",
        "locale",
        "unread-slicer",
        "measure-filter",
        "aggregated-filter",
        "empty-in",
    ] {
        let mut project = project();
        let inv = &mut project.inventory;
        let page = inv.pages.get_mut(0).unwrap();
        let code = crate::codes::INVALID_VALUE;
        match case {
            "page-binding" => page.binding = Some(page_binding(&b, "Drillthrough")),
            "report-blocker" => inv.report.filter_blocker = Some(code),
            "page-blocker" => page.filter_blocker = Some(code),
            "visual-blocker" => page.visuals.get_mut(0).unwrap().filter_blocker = Some(code),
            "locale" => inv.report.locale = Some(b.text("fr-FR").unwrap()),
            "unread-slicer" => {
                let v = page.visuals.get_mut(0).unwrap();
                v.visual_type = Some(b.text("slicer").unwrap());
                v.status.read = false;
                v.facts.plain_slicer_data = true;
                v.content = Some(crate::inventory::Content::Slicer(b.text("Basic").unwrap()));
                v.slicer_objects_read = true;
            }
            _ => {
                let Some(Predicate::In { field, values }) =
                    page.filters.get_mut(0).unwrap().predicate.as_mut()
                else {
                    panic!("expected in filter")
                };
                match case {
                    "measure-filter" => field.kind = FieldKind::Measure,
                    "aggregated-filter" => field.aggregate = Some(0),
                    _ => *values = Default::default(),
                }
            }
        }
        assert!(
            state::expected(inv, &inv.pages[0], &project.production.bindings, settings()).is_none(),
            "{case}"
        );
    }
}

#[test]
fn refused_saved_filter_has_no_expected_state() {
    let mut project = project();
    let inv = &mut project.inventory;
    assert!(
        state::expected(inv, &inv.pages[0], &project.production.bindings, settings()).is_some()
    );
    inv.pages
        .get_mut(0)
        .unwrap()
        .filters
        .get_mut(0)
        .unwrap()
        .refused_by = Some(crate::codes::INVALID_VALUE);
    assert!(
        state::expected(inv, &inv.pages[0], &project.production.bindings, settings()).is_none()
    );
}

#[test]
fn unsafe_visual_filter_holds_only_its_owner() {
    let budget = Budget::new(Limits::default());
    let mut project = project();
    let inv = &mut project.inventory;
    let page = inv.pages.get_mut(0).unwrap();
    let filter = page.filters.pop().unwrap();
    let owner = page
        .visuals
        .iter_mut()
        .find(|v| v.name.as_deref() == Some(BAR))
        .unwrap();
    budget.list_push(&mut owner.filters, filter).unwrap();
    let mut document: serde_json::Value = serde_json::from_slice(include_bytes!(
        "../../../../tests/fixtures/invented_comparison/capture.json"
    ))
    .unwrap();
    let saved = &mut document["pages"][0]["state"]["filters"]["value"][0];
    saved["scope"] = serde_json::json!("visual");
    saved["ownerId"] = serde_json::json!(BAR);
    let state: State = serde_json::from_value(document["pages"][0]["state"].clone()).unwrap();
    document["pages"][0]["stateKey"] = serde_json::json!(state.key().unwrap());
    let capture = Capture::parse(&serde_json::to_vec(&document).unwrap()).unwrap();

    inv.model
        .as_mut()
        .unwrap()
        .tables
        .get_mut(0)
        .unwrap()
        .columns
        .iter_mut()
        .find(|c| c.name.as_str() == "Cohort")
        .unwrap()
        .expression = Some(budget.text("FORMAT(TODAY(), \"d\")").unwrap());
    let report = project.compare(
        Evidence::Capture(&capture),
        settings(),
        &mut Requests::default(),
    );
    for (id, reason) in [(BAR, Reason::ClockDependent), (LINE, Reason::QueryNotRun)] {
        let visual = report.pages[0].visuals.iter().find(|v| v.id == id).unwrap();
        assert_eq!(visual.values.reasons, [reason], "{id}");
    }
}

#[test]
fn and_filters_preserve_scoped_native_literals() {
    let b = Budget::new(Limits::default());
    for (model_type, left, expected_value) in [
        (
            "decimal",
            Scalar::Decimal(b.text("1.2345").unwrap()),
            serde_json::json!("12345"),
        ),
        (
            "double",
            Scalar::Decimal(b.text("1.2345").unwrap()),
            serde_json::json!("1.2345"),
        ),
        (
            "dateTime",
            Scalar::DateTime(b.text("2026-01-02 03:04:05.000").unwrap()),
            serde_json::json!("2026-01-02T03:04:05"),
        ),
        ("boolean", Scalar::Boolean(true), serde_json::json!(true)),
    ] {
        let mut first = project();
        let mut second = project();
        let bindings = &first.production.bindings;
        let inv = &mut first.inventory;
        let table = inv.model.as_mut().unwrap().tables.get_mut(0).unwrap();
        table
            .columns
            .iter_mut()
            .find(|c| c.name.as_str() == "Cohort")
            .unwrap()
            .data_type = Some(b.text(model_type).unwrap());
        let page = inv.pages.get_mut(0).unwrap();
        let original = page.filters.get_mut(0).unwrap();
        let mut predicates = [
            original.predicate.take().unwrap(),
            second
                .inventory
                .pages
                .get_mut(0)
                .unwrap()
                .filters
                .get_mut(0)
                .unwrap()
                .predicate
                .take()
                .unwrap(),
        ];
        let first = &mut predicates[0];
        let Predicate::In { values, .. } = first else {
            panic!("expected in filter")
        };
        *values = Default::default();
        b.list_push(values, left).unwrap();
        let Predicate::In { values, .. } = &mut predicates[1] else {
            panic!("expected in filter")
        };
        *values = Default::default();
        b.list_push(values, Scalar::Null).unwrap();
        let [first, second] = predicates;
        original.predicate = Some(Predicate::And {
            left: b.boxed(first).unwrap(),
            right: b.boxed(second).unwrap(),
        });
        let expected = state::expected(inv, &inv.pages[0], bindings, settings()).unwrap();
        let [left, right] = expected.state.filters.value.as_slice() else {
            panic!("expected two flattened filters")
        };
        assert_eq!(left.values, [expected_value], "{model_type}");
        assert_eq!(right.values, [serde_json::Value::Null]);
        assert_eq!(left.scope, "page");
        assert_eq!(left.owner_id, inv.pages[0].name.as_deref().unwrap());
    }
}

#[test]
fn unproved_saved_controls_have_no_expected_key() {
    let budget = Budget::new(Limits::default());
    for case in [
        "bookmark",
        "default-sort",
        "hierarchy",
        "slicer-selection",
        "not-in",
    ] {
        let mut project = project();
        let inv = &mut project.inventory;
        if case == "bookmark" {
            budget
                .list_push(
                    &mut inv.bookmarks,
                    Bookmark {
                        status: Disposition {
                            read: true,
                            refused_by: None,
                            position: inv.report_status.position.clone(),
                        },
                        name: None,
                        display_name: None,
                        page: None,
                        state_version: None,
                        sections: Default::default(),
                        options: Default::default(),
                    },
                )
                .unwrap();
        }
        let page = inv.pages.get_mut(0).unwrap();
        match case {
            "default-sort" => {
                page.visuals
                    .get_mut(0)
                    .unwrap()
                    .query
                    .as_mut()
                    .unwrap()
                    .default_sort = Some(true)
            }
            "hierarchy" => {
                page.visuals
                    .get_mut(0)
                    .unwrap()
                    .query
                    .as_mut()
                    .unwrap()
                    .roles
                    .get_mut(0)
                    .unwrap()
                    .projections
                    .get_mut(0)
                    .unwrap()
                    .field
                    .kind = FieldKind::Hierarchy;
            }
            "slicer-selection" => {
                let visual = page.visuals.get_mut(0).unwrap();
                visual.visual_type = Some(budget.text("slicer").unwrap());
                visual.slicer_objects_read = true;
                visual.facts.plain_slicer_data = true;
                visual.content = Some(crate::inventory::Content::Slicer(
                    budget.text("Basic").unwrap(),
                ));
                visual.selection = Some(SlicerSelection {
                    predicate: None,
                    refused_by: None,
                    binding_blocker: None,
                });
            }
            "not-in" => {
                let saved = page.filters.get_mut(0).unwrap();
                saved.predicate = Some(Predicate::Not {
                    expression: budget.boxed(saved.predicate.take().unwrap()).unwrap(),
                });
            }
            _ => {}
        }
        assert!(
            state::expected(inv, &inv.pages[0], &project.production.bindings, settings()).is_none(),
            "{case}"
        );
    }
}

#[test]
fn clock_dependence_cannot_be_excluded_with_model_context_or_calculation() {
    let budget = Budget::new(Limits::default());
    let capture = Capture::parse(include_bytes!(
        "../../../../tests/fixtures/invented_comparison/capture.json"
    ))
    .unwrap();
    for kind in [
        Some(ModelContextKind::Culture),
        Some(ModelContextKind::Perspective),
        Some(ModelContextKind::Expression),
        Some(ModelContextKind::Role),
        None,
    ] {
        let mut project = project();
        let model = project.inventory.model.as_mut().unwrap();
        if let Some(kind) = kind {
            budget
                .list_push(
                    &mut model.context,
                    ModelContext {
                        status: Disposition {
                            read: true,
                            refused_by: None,
                            position: model.status.position.clone(),
                        },
                        kind,
                        name: budget.text("Invented").unwrap(),
                        role_filters: None,
                        qna_only: false,
                    },
                )
                .unwrap();
        } else {
            let column = model
                .tables
                .get_mut(0)
                .unwrap()
                .columns
                .iter_mut()
                .find(|c| c.name.as_str() == "Amount")
                .unwrap();
            column.expression = Some(budget.text("TODAY()").unwrap());
        }
        let report = project.compare(
            Evidence::Capture(&capture),
            settings(),
            &mut Requests::default(),
        );
        assert_eq!(
            report.pages[0]
                .visuals
                .iter()
                .find(|v| v.id == BAR)
                .unwrap()
                .values
                .reasons,
            [Reason::ClockDependent],
            "{kind:?}"
        );
    }
}

#[test]
fn dynamic_app_never_uses_the_static_query_seam() {
    for case in ["input", "action", "selection", "request", "fused"] {
        let mut project = project();
        let app = &mut project.production.app_input;
        let id = app.dashboards[0].id.clone();
        match case {
            "input" => app.inputs.push(AppParameter {
                key: "today".into(),
                input: serde_json::from_value(serde_json::json!({
                    "kind":"clock","id":"clock:TODAY","valueType":"date","default":{"kind":"date","value":"2026-01-01"},
                    "expiry":"midnight","timeZone":"UTC"
                })).unwrap(),
                tableau_format: None, opening: None,
            }),
            "action" => app.actions.push(AppAction::Refused {
                id, caption: "Invented".into(), export: "invented".into(), sources: vec![],
                construct: "invented".into(), reason: "invented".into(),
            }),
            "selection" => app.selections.push(AppSelection {
                sheet: id, export: "invented".into(), layer_panes: vec![], actions: vec![], once: false,
            }),
            "request" => app.requests.push(rfm_ir::app::AppRequest {
                name: "invented".into(), export: "invented".into(), dashboard: id, issuers: vec![],
            }),
            _ => app.fused.push(AppFusedQuery {
                name: "invented".into(), export: "invented".into(), dashboard: id,
                members: vec![], inputs: vec![], variants: vec![],
            }),
        }
        let mut query = Requests::default();
        assert_eq!(
            bar_reason(&project, &mut query),
            [Reason::UnsupportedState],
            "{case}"
        );
        assert!(query.0.is_empty(), "{case}");
    }
}
