#![allow(
    clippy::unwrap_used,
    reason = "synthetic scenario fixtures must resolve"
)]

use super::*;
use rfm_ir::NodeKind;
use rfm_ir::oracle::{ORACLE_SCHEMA_VERSION, StepEffect};
use rfm_ir::plan::{DataPlan, InputValue, Literal, PlanInput};
use rfm_ir::semantic::{ActionMapping, FIELD};
use rfm_ir::workbook::kind::{DASHBOARD, WORKSHEET};
use serde_json::json;
use std::io::Cursor;

const A: &str = "Source Filtered";
const B: &str = "Range Row";
const C: &str = "Range Or Null";
const T: &str = "Range Non Null";
const U: &str = "Action Show All";
const V: &str = "Action Exclude All";

struct Fixture {
    model: SemanticModel,
    saved: DataPlan,
}

fn worksheet(name: &str) -> NodeId {
    NodeId::root(WORKSHEET, name)
}

fn filter(name: &str, sources: &[&str], targets: &[&str], fields: &[&str]) -> ActionInfo {
    serde_json::from_value(json!({
        "id": NodeId::root(NodeKind::new("action"), name),
        "name": name,
        "actionType": "filter",
        "activation": "select",
        "sources": sources.iter().copied().map(worksheet).collect::<Vec<_>>(),
        "targets": targets.iter().copied().map(worksheet).collect::<Vec<_>>(),
        "mappings": fields.iter().map(|name| ActionMapping {
            source: None,
            target: ResolvedField {
                reference: FieldRef::new(Some("federated.shop"), &format!("[{name}]")),
                instance: None,
                field: Some(NodeId::root(FIELD, "federated.shop").child(FIELD, name)),
            },
        }).collect::<Vec<_>>(),
        "clearing": "showAll",
    }))
    .unwrap()
}

fn fixture(actions: Vec<ActionInfo>) -> Fixture {
    let xml = include_str!("../../../plan/tests/fixtures/filters_variants.twb").replacen(
        "<rows>[federated.shop].[none:Area:nk]</rows>",
        "<rows>[federated.shop].[none:Area:nk] / [federated.shop].[none:Channel:nk]</rows>",
        1,
    );
    fixture_from_xml(&xml, actions)
}

fn fixture_from_xml(xml: &str, mut actions: Vec<ActionInfo>) -> Fixture {
    let raw = rfm_tableau::read(
        Cursor::new(xml.as_bytes()),
        "Filters.twb",
        &rfm_tableau::Limits::default(),
    )
    .unwrap();
    let workbook = rfm_tableau::extract(&raw).unwrap().workbook;
    let mut model = rfm_resolve::resolve(&workbook).model;
    let old_filters: BTreeSet<_> = model
        .filters
        .iter()
        .filter(|f| !f.drivers.actions.is_empty())
        .map(|f| f.id.clone())
        .collect();
    model.filters.retain(|f| !old_filters.contains(&f.id));
    for sheet in &mut model.worksheets {
        sheet.filters.retain(|id| !old_filters.contains(id));
    }
    actions.sort_by(|a, b| a.id.cmp(&b.id));
    for action in &mut actions {
        action.sources.sort();
        action.targets.sort();
    }
    model.actions = actions;
    let exclude: BTreeSet<_> = model
        .actions
        .iter_mut()
        .filter(|a| a.clearing == Some(ActionClearing::ExcludeAll))
        .map(|a| {
            a.clearing = Some(ActionClearing::ShowAll);
            a.id.clone()
        })
        .collect();
    // Give the exclude-all targets a saved action filter, as in the workbook fixture.
    model = rfm_plan::with_action_filters(&model).into_owned();
    for action in &mut model.actions {
        if exclude.contains(&action.id) {
            action.clearing = Some(ActionClearing::ExcludeAll);
        }
    }
    let names = rfm_plan::NameMap::synthetic(&workbook);
    let saved = rfm_plan::plan(&model, &names, &rfm_plan::PlanOptions::default()).plan;
    Fixture { model, saved }
}

fn select(worksheet: &str, value: &str) -> Step {
    Step::SelectMarks {
        worksheet: worksheet.into(),
        field: "Area".into(),
        values: vec![NativeValue::String(value.into())],
        mode: SelectionMode::Replace,
    }
}

fn clear(worksheet: &str) -> Step {
    Step::ClearSelection {
        worksheet: worksheet.into(),
    }
}

fn click(worksheet: &str) -> Step {
    serde_json::from_value(json!({
        "op": "selectByClick", "worksheet": worksheet, "mark": {"point": {"x": 1, "y": 2}},
    }))
    .unwrap()
}

fn mark(worksheet: &str, area: &str) -> SelectionState {
    let mut columns = vec![json!({
        "fieldName": "Area", "fieldId": "[federated.shop].[none:Area:nk]", "dataType": "string",
    })];
    let mut row = vec![json!({"value": area, "formatted": area})];
    if worksheet == A {
        columns.push(json!({
                "fieldName": "Channel", "fieldId": "[federated.shop].[none:Channel:nk]", "dataType": "string",
            }));
        row.push(json!({"value": "Web", "formatted": "Web"}));
    }
    serde_json::from_value(json!({
        "worksheet": worksheet,
        "tables": [{"columns": columns, "rows": [row]}],
    }))
    .unwrap()
}

fn hole(worksheet: &str) -> SelectionState {
    serde_json::from_value(json!({
            "worksheet": worksheet, "tables": [{
                "columns": [{"fieldName": "Amount", "fieldId": "[federated.shop].[sum:Amount:qk]", "dataType": "float"}],
                "rows": [[{"value": 1, "formatted": "1"}]],
            }],
        }))
        .unwrap()
}

fn sample(id: &str, steps: Vec<Step>, selections: Vec<SelectionState>) -> ScenarioCapture {
    ScenarioCapture {
        id: id.into(),
        steps,
        failure: None,
        step_effects: Vec::new(),
        state: EffectiveState {
            active_sheet: "Board".into(),
            selections,
            ..EffectiveState::default()
        },
        sheets: Vec::new(),
        timings: Default::default(),
    }
}

fn recorded_click(index: u32) -> StepEffect {
    StepEffect {
        step: index,
        selected_marks: 1,
        parameters_changed: Vec::new(),
        selection: None,
    }
}

fn capture(mut scenarios: Vec<ScenarioCapture>) -> OracleCapture {
    scenarios.insert(0, sample(DEFAULT_SCENARIO_ID, Vec::new(), Vec::new()));
    serde_json::from_value(json!({
            "schemaVersion": ORACLE_SCHEMA_VERSION,
            "source": {
                "viewUrl": "https://example.invalid/views/Filters/Board", "workbook": "Filters",
                "initialSheet": "Board", "publishedSheets": [], "viewport": { "width": 800, "height": 600 },
            },
            "provenance": rfm_ir::oracle::Provenance::default(),
            "timings": rfm_ir::oracle::CaptureTimings::default(),
            "parameters": [],
            "scenarios": scenarios,
        }))
        .unwrap()
}

impl Fixture {
    fn apply(
        &self,
        capture: &OracleCapture,
        id: &str,
        d: Option<Deviation>,
    ) -> Result<Applied, ScenarioError> {
        apply_capture(
            &self.model,
            &self.saved.inputs,
            capture.scenario(id).unwrap(),
            &CaptureContext::new(Some(capture), &self.saved.actions),
            d,
        )
    }

    fn state<'a>(
        &self,
        applied: &'a Applied,
        action: &str,
        target: &str,
    ) -> Option<&'a FilterPredicate> {
        applied
            .state
            .get(self.input(action, target))
            .and_then(InputValue::predicate)
    }

    fn input(&self, action: &str, target: &str) -> &str {
        &self
            .saved
            .actions
            .iter()
            .find(|f| f.caption == action)
            .unwrap()
            .writes
            .iter()
            .find(|w| w.target == worksheet(target))
            .unwrap()
            .input
    }

    fn chronology<'a>(
        &'a self,
        capture: &'a OracleCapture,
        id: &str,
    ) -> Vec<replay::SelectionStep<'a>> {
        // Return references to the scenario, never to the short-lived context itself.
        let context = CaptureContext::new(Some(capture), &self.saved.actions);
        let initial = context.default_selection_holders();
        replay::analyze(
            &self.model,
            capture.scenario(id).unwrap(),
            &context,
            initial.as_ref(),
            None,
        )
        .unwrap()
    }
}

fn including(value: &str) -> FilterPredicate {
    FilterPredicate::members(vec![Literal::String {
        value: value.into(),
    }])
}

#[test]
fn later_action_releases_the_older_tuple_only_on_shared_targets() {
    let f = fixture(vec![
        filter("G", &[A], &[B, T, U], &["Area", "Channel"]),
        filter("F", &[B], &[A, T, U], &["Area"]),
    ]);
    let capture = capture(vec![sample(
        "s",
        vec![select(A, "North"), select(B, "South")],
        vec![mark(A, "North"), mark(B, "South")],
    )]);
    let planned = f.apply(&capture, "s", None).unwrap();
    for target in [T, U] {
        assert_eq!(f.state(&planned, "G", target), Some(&FilterPredicate::All));
        assert_eq!(f.state(&planned, "F", target), Some(&including("South")));
    }
    assert!(
        matches!(f.state(&planned, "G", B), Some(FilterPredicate::Tuples { rows, .. }) if rows.len() == 1 && rows[0].len() == 2)
    );
    assert_eq!(f.state(&planned, "F", A), Some(&including("South")));
}

#[test]
fn clearing_the_winner_does_not_restore_released_filters() {
    let f = fixture(vec![
        filter("G", &[A], &[B, T], &["Area"]),
        filter("F", &[B], &[A, T], &["Area"]),
    ]);
    let capture = capture(vec![sample(
        "s",
        vec![select(A, "North"), select(B, "South"), clear(B)],
        vec![mark(A, "North")],
    )]);
    let planned = f.apply(&capture, "s", None).unwrap();
    assert_eq!(f.state(&planned, "G", T), Some(&FilterPredicate::All));
    assert_eq!(f.state(&planned, "F", T), Some(&FilterPredicate::All));
    assert_eq!(f.state(&planned, "G", B), Some(&including("North")));
}

#[test]
fn co_source_is_planned_as_cleared_and_the_later_tuple_wins() {
    let f = fixture(vec![filter("F", &[A, B], &[T], &["Area"])]);
    let capture = capture(vec![sample(
        "s",
        vec![select(A, "North"), select(B, "South")],
        vec![mark(B, "South")],
    )]);
    let steps = f.chronology(&capture, "s");
    assert!(steps[0].skip_marks);
    assert_eq!(
        steps[0]
            .clearings
            .get(f.input("F", T))
            .and_then(InputValue::predicate),
        Some(&FilterPredicate::All),
    );
    let planned = f.apply(&capture, "s", None).unwrap();
    assert_eq!(f.state(&planned, "F", T), Some(&including("South")));
}

#[test]
fn a_capture_cannot_keep_a_co_source_after_its_selection_was_cleared() {
    let f = fixture(vec![filter("F", &[A, B], &[T], &["Area"])]);
    let capture = capture(vec![sample(
        "s",
        vec![select(A, "North"), select(B, "South")],
        vec![mark(A, "North"), mark(B, "South")],
    )]);
    let reason = f.apply(&capture, "s", None).unwrap_err().reason;
    assert_eq!(
        reason,
        format!(
            "the capture holds a selection on `{A}` after a selection on `{B}`, which shares a filter action with it and so clears it"
        )
    );
}

#[test]
fn a_nonplanned_filter_competing_with_a_held_filter_is_refused() {
    let mut f = fixture(vec![filter("G", &[A], &[T], &["Area"])]);
    f.model
        .actions
        .insert(0, filter("F", &[B], &[T], &["Area"]));
    let capture = capture(vec![sample(
        "s",
        vec![select(A, "North"), select(B, "South")],
        vec![mark(A, "North"), mark(B, "South")],
    )]);
    let reason = f.apply(&capture, "s", None).unwrap_err().reason;
    assert_eq!(
        reason,
        format!(
            "a selection on `{B}` runs `F`, which is not planned, on `{T}`, where `G` filters: whether it releases `G` is not modelled"
        )
    );
}

#[test]
fn clearing_a_co_source_with_a_parameter_action_is_refused() {
    let mut parameter = filter("Parameter", &[A], &[], &[]);
    parameter.action_type = ActionType::Parameter;
    let f = fixture(vec![filter("F", &[A, B], &[T], &["Area"]), parameter]);
    let capture = capture(vec![sample(
        "s",
        vec![select(A, "North"), select(B, "South")],
        vec![mark(B, "South")],
    )]);
    let reason = f.apply(&capture, "s", None).unwrap_err().reason;
    assert!(
        reason.contains("whether Tableau then keeps the parameter's value is not established"),
        "{reason}"
    );
}

#[test]
fn a_parameter_taken_step_that_would_clear_a_co_source_is_refused() {
    let mut parameter = filter("Parameter", &[B], &[], &["Area"]);
    parameter.action_type = ActionType::Parameter;
    parameter.parameter = Some(NodeId::root(FIELD, "Parameters").child(FIELD, "Choice"));
    let f = fixture(vec![filter("F", &[A, B], &[T], &["Area"]), parameter]);
    let mut scenario = sample(
        "s",
        vec![select(A, "North"), click(B)],
        vec![mark(A, "North")],
    );
    scenario.step_effects = vec![StepEffect {
        step: 1,
        selected_marks: 0,
        parameters_changed: vec!["Choice".into()],
        selection: None,
    }];
    let capture = capture(vec![scenario]);
    let reason = f.apply(&capture, "s", None).unwrap_err().reason;
    assert!(
        reason.contains("a parameter action took the selection"),
        "{reason}"
    );
}

#[test]
fn a_sheet_activation_between_interacting_steps_is_refused() {
    let mut f = fixture(vec![filter("F", &[A, B], &[T], &["Area"])]);
    let other = NodeId::root(DASHBOARD, "Other");
    f.model
        .worksheets
        .iter_mut()
        .find(|s| s.name == B)
        .unwrap()
        .visibility
        .dashboards
        .push(other);
    let mut scenario = sample(
        "s",
        vec![
            select(A, "North"),
            Step::ActivateSheet {
                sheet: "Other".into(),
            },
            select(B, "South"),
        ],
        vec![mark(B, "South")],
    );
    scenario.state.active_sheet = "Other".into();
    let capture = capture(vec![scenario]);
    let reason = f.apply(&capture, "s", None).unwrap_err().reason;
    assert!(reason.contains("an ActivateSheet lies between"), "{reason}");
}

#[test]
fn the_accumulation_deviation_uses_the_exact_prefix_and_keeps_both_filters() {
    let f = fixture(vec![
        filter("G", &[A], &[T], &["Area"]),
        filter("F", &[B], &[T], &["Area"]),
    ]);
    let full = sample(
        "s",
        vec![select(A, "North"), select(B, "South")],
        vec![mark(B, "South")],
    );
    let prefix = sample("prefix", vec![select(A, "North")], vec![mark(A, "North")]);
    let different = sample("different", vec![select(A, "West")], vec![mark(A, "West")]);
    let without_prefix = capture(vec![full.clone(), different]);
    let with_prefix = capture(vec![full, prefix]);
    let planned = f
        .apply(&with_prefix, "s", Some(Deviation::FiltersAccumulate))
        .unwrap();
    assert_eq!(f.state(&planned, "G", T), Some(&including("North")));
    assert_eq!(f.state(&planned, "F", T), Some(&including("South")));
    let reason = f
        .apply(&without_prefix, "s", Some(Deviation::FiltersAccumulate))
        .unwrap_err()
        .reason;
    assert!(reason.contains("exact prefix"), "{reason}");
}

#[test]
fn releasing_all_targets_clears_the_older_source_even_if_its_clearing_excludes_all() {
    for clearing in [ActionClearing::ShowAll, ActionClearing::ExcludeAll] {
        let mut older = filter("G", &[A], &[T, U, V], &["Area"]);
        older.clearing = Some(clearing);
        let f = fixture(vec![older, filter("F", &[B], &[T, U, V], &["Area"])]);
        let select_both = vec![select(A, "North"), select(B, "South")];
        let mut clear_both = select_both.clone();
        clear_both.extend([clear(B), clear(A)]);
        let capture = capture(vec![
            sample("select", select_both, vec![mark(B, "South")]),
            sample("clear", clear_both, vec![]),
        ]);
        let selected = f.apply(&capture, "select", None).unwrap();
        let cleared = f.apply(&capture, "clear", None).unwrap();
        for target in [T, U, V] {
            assert_eq!(f.state(&selected, "G", target), Some(&FilterPredicate::All));
            assert_eq!(f.state(&selected, "F", target), Some(&including("South")));
            assert_eq!(f.state(&cleared, "G", target), Some(&FilterPredicate::All));
            assert_eq!(f.state(&cleared, "F", target), Some(&FilterPredicate::All));
        }
    }
}

#[test]
fn a_capture_cannot_keep_a_source_released_on_every_target() {
    let f = fixture(vec![
        filter("G", &[A], &[T], &["Area"]),
        filter("F", &[B], &[T], &["Area"]),
    ]);
    let capture = capture(vec![sample(
        "s",
        vec![select(A, "North"), select(B, "South")],
        vec![mark(A, "North"), mark(B, "South")],
    )]);
    assert_eq!(
        f.apply(&capture, "s", None).unwrap_err().reason,
        format!(
            "the capture holds a selection on `{A}`, whose filter actions a selection on `{B}` releases on every target"
        ),
    );
}

#[test]
fn a_clear_leaves_previously_released_targets_at_all() {
    let mut older = filter("G", &[A], &[T, U], &["Area"]);
    older.clearing = Some(ActionClearing::ExcludeAll);
    let f = fixture(vec![older, filter("F", &[B], &[T], &["Area"])]);
    let capture = capture(vec![sample(
        "s",
        vec![select(A, "North"), select(B, "South"), clear(A)],
        vec![mark(B, "South")],
    )]);
    let planned = f.apply(&capture, "s", None).unwrap();
    assert_eq!(f.state(&planned, "G", T), Some(&FilterPredicate::All));
    assert_eq!(f.state(&planned, "G", U), Some(&FilterPredicate::Empty));
    assert_eq!(f.state(&planned, "F", T), Some(&including("South")));
}

#[test]
fn a_new_selection_releases_a_filter_after_its_source_was_cleared() {
    let mut older = filter("G", &[A], &[T, U], &["Area", "Channel", "Client"]);
    older.clearing = Some(ActionClearing::ExcludeAll);
    let xml = include_str!("../../../plan/tests/fixtures/filters_variants.twb").replacen(
        "<rows>[federated.shop].[none:Area:nk]</rows>",
        concat!(
            "<rows>[federated.shop].[none:Area:nk] / [federated.shop].[none:Channel:nk]",
            " / [federated.shop].[none:Client:nk]</rows>",
        ),
        1,
    );
    let f = fixture_from_xml(&xml, vec![older, filter("F", &[B], &[A, T, U], &["Area"])]);
    let mut steps = vec![select(A, "North"), clear(A)];
    let cleared = sample("cleared", steps.clone(), Vec::new());
    steps.push(select(B, "South"));
    let capture = capture(vec![cleared, sample("s", steps, vec![mark(B, "South")])]);
    let cleared = f.apply(&capture, "cleared", None).unwrap();
    let planned = f.apply(&capture, "s", None).unwrap();
    for target in [T, U] {
        assert_eq!(
            f.state(&cleared, "G", target),
            Some(&FilterPredicate::Empty)
        );
        assert_eq!(f.state(&planned, "G", target), Some(&FilterPredicate::All));
        assert_eq!(f.state(&planned, "F", target), Some(&including("South")));
    }
    let released =
        [T, U].map(|target| (f.input("G", target).to_owned(), FilterPredicate::All.into()));
    assert_eq!(
        f.chronology(&capture, "s")[2].releases,
        BTreeMap::from(released)
    );
}

#[test]
fn a_hole_only_click_neither_clears_co_sources_nor_releases_their_filters() {
    let mut f = fixture(vec![
        filter("Shared", &[B, C], &[U], &["Area"]),
        filter("G", &[A], &[T, V], &["Area"]),
        filter("F", &[B], &[T], &["Area"]),
        filter("Unserved", &[B], &[V], &["Area"]),
    ]);
    for record in &mut f.saved.actions {
        if let Some(source) = record
            .sources
            .iter_mut()
            .find(|s| s.worksheet == worksheet(B))
        {
            source.grains.push(rfm_ir::plan::SourceGrain {
                pane: source.grains.len() + 1,
                absent: vec![],
                columns: vec![],
                no_dimension: true,
            });
        }
    }
    let unserved = f
        .saved
        .actions
        .iter_mut()
        .find(|a| a.caption == "Unserved")
        .unwrap();
    let write = &mut unserved.writes[0];
    let input = f
        .saved
        .inputs
        .iter_mut()
        .find(|i| i.id() == write.input)
        .unwrap();
    write.input = rfm_plan::unserved_action_input(&write.target, &unserved.id);
    write.fields.clear();
    if let PlanInput::Filter { id, .. } = input {
        id.clone_from(&write.input);
    }
    let mut state = sample(
        "s",
        vec![select(A, "North"), select(C, "West"), click(B)],
        vec![mark(A, "North"), mark(C, "West"), hole(B)],
    );
    state.step_effects.push(recorded_click(2));
    let before = sample(
        "before",
        vec![select(A, "North"), select(C, "West")],
        vec![mark(A, "North"), mark(C, "West")],
    );
    let capture = capture(vec![before, state]);
    let before = f.apply(&capture, "before", None).unwrap();
    let planned = f.apply(&capture, "s", None).unwrap();
    assert_eq!(f.state(&planned, "Shared", U), Some(&including("West")));
    assert_eq!(f.state(&planned, "G", T), Some(&including("North")));
    assert_eq!(f.state(&planned, "Unserved", V), None);
    assert_eq!(planned.state, before.state);
}

#[test]
fn a_hole_only_click_without_a_hole_pane_is_refused() {
    let f = fixture(vec![filter("F", &[B], &[T], &["Area"])]);
    let mut state = sample("s", vec![click(B)], vec![hole(B)]);
    state.step_effects.push(recorded_click(0));
    let capture = capture(vec![state]);
    let reason = f.apply(&capture, "s", None).unwrap_err().reason;
    assert!(
        reason.contains("the selected marks have no value of"),
        "{reason}"
    );
}

fn bare_group() -> Fixture {
    let xml = include_str!("../../../plan/tests/fixtures/groups_bins.twb")
        .replace("[Region]", "[Region:Team]")
        .replace("[none:Region:nk]", "[Region:Team]");
    let mut group = filter("F", &["Region Sales"], &["Area Group Sales"], &[]);
    group.all_fields = true;
    fixture_from_xml(&xml, vec![group])
}

fn group_click(field: &str) -> ScenarioCapture {
    let mut group = mark("Region Sales", "North");
    group.tables[0].columns[0].field_id = Some(format!("[federated.shop].[{field}]"));
    group.tables[0].columns[0].field_name = "Region:Team".into();
    let mut scenario = sample("s", vec![click("Region Sales")], vec![group]);
    scenario.step_effects.push(recorded_click(0));
    scenario
}

#[test]
fn a_bare_group_id_writes_its_selected_member() {
    let f = bare_group();
    let capture = capture(vec![group_click("Region:Team")]);
    let planned = f.apply(&capture, "s", None).unwrap();
    assert_eq!(
        f.state(&planned, "F", "Area Group Sales"),
        Some(&including("North"))
    );
}

#[test]
fn a_bare_id_that_is_not_a_dimension_in_the_source_grain_is_refused() {
    let f = bare_group();
    for field in ["Not present", "Area", "sum:Amount:qk"] {
        let capture = capture(vec![group_click(field)]);
        let reason = f.apply(&capture, "s", None).unwrap_err().reason;
        assert!(
            reason.contains("the selected marks have no field"),
            "{field}: {reason}"
        );
    }
}

#[test]
fn mixed_marks_still_refuse_the_absent_field_and_unrecorded_clicks_do_not_replay() {
    let f = fixture(vec![filter("F", &[B], &[T], &["Area"])]);
    let no_effect = sample("no-effect", vec![click(B)], vec![mark(B, "South")]);
    let mut both = mark(B, "South");
    both.tables.extend(hole(B).tables);
    let mut mixed = sample("mixed", vec![click(B)], vec![both]);
    mixed.step_effects.push(recorded_click(0));
    let capture = capture(vec![no_effect, mixed]);
    assert_eq!(
        f.apply(&capture, "no-effect", None).unwrap_err().reason,
        format!("whether the click on `{B}` selected a mark is not recorded"),
    );
    let reason = f.apply(&capture, "mixed", None).unwrap_err().reason;
    assert!(reason.contains("selectionFieldAbsent"), "{reason}");
}

#[test]
fn a_click_that_leaves_the_pointer_on_a_hover_filter_is_refused() {
    let mut hover = filter("Brush filter", &[B], &[T], &["Area"]);
    hover.activation = Some(Activation::Hover);
    let f = fixture(vec![hover]);
    let mut state = sample("s", vec![click(B)], vec![mark(B, "South")]);
    state.step_effects.push(recorded_click(0));
    let capture = capture(vec![state]);
    assert_eq!(
        f.apply(&capture, "s", None).unwrap_err().reason,
        format!(
            "a click on `{B}` rests the pointer on a mark, which runs the hover action `Brush filter`; hover actions are not modelled"
        ),
    );
}

#[test]
fn a_source_without_saved_grains_releases_when_its_marks_are_dimensional() {
    let mut f = fixture(vec![
        filter("G", &[A], &[T, U], &["Area"]),
        filter("F", &[B], &[T], &["Area"]),
    ]);
    f.saved
        .actions
        .iter_mut()
        .find(|a| a.caption == "F")
        .unwrap()
        .sources
        .clear();
    let capture = capture(vec![sample(
        "s",
        vec![select(A, "North"), select(B, "South")],
        vec![mark(A, "North"), mark(B, "South")],
    )]);
    let planned = f.apply(&capture, "s", None).unwrap();
    assert_eq!(f.state(&planned, "F", T), Some(&including("South")));
    assert_eq!(f.state(&planned, "G", T), Some(&FilterPredicate::All));
}

#[test]
fn a_source_without_saved_grains_needs_marks_instead_of_assuming_a_write() {
    let mut f = fixture(vec![filter("F", &[A], &[T], &["Area"])]);
    f.saved.actions[0].sources.clear();
    let capture = capture(vec![sample(
        "s",
        vec![select(A, "North"), clear(A)],
        vec![],
    )]);
    assert_eq!(
        f.apply(&capture, "s", None).unwrap_err().reason,
        format!(
            "`{A}` is not planned, so whether it draws a pane with no dimension for `F`, and so whether `F` filtered, is not recorded"
        ),
    );
}

#[test]
fn a_source_without_saved_grains_does_not_release_its_other_action() {
    let mut f = fixture(vec![
        filter("G", &[A], &[T], &["Area"]),
        filter("F", &[A], &[T], &["Area"]),
    ]);
    f.saved
        .actions
        .iter_mut()
        .find(|a| a.caption == "F")
        .unwrap()
        .sources
        .clear();
    let capture = capture(vec![sample(
        "s",
        vec![select(A, "North")],
        vec![mark(A, "North")],
    )]);
    assert!(f.chronology(&capture, "s")[0].releases.is_empty());
    let planned = f.apply(&capture, "s", None).unwrap();
    assert_eq!(f.state(&planned, "F", T), Some(&including("North")));
    assert_eq!(f.state(&planned, "G", T), Some(&including("North")));
}
