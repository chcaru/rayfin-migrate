#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test helpers may panic"
)]
//! Scenario steps on the filters a worksheet already has, on the synthetic workbook of
//! `rfm-plan`'s filter variants: steps name a filter as Tableau does, change it where it is (on
//! every worksheet sharing it), set ranges, and clear a selection through the actions' clearing
//! option.

use std::{collections::BTreeSet, io::Cursor};

use rfm_ir::NodeId;
use rfm_ir::oracle::{
    CaptureTimings, DatePeriod, DateRange, EffectiveState, FilterUpdateMode, NativeValue,
    ORACLE_SCHEMA_VERSION, OracleCapture, Provenance, RangeNullOption, ScenarioCapture, Step,
};
use rfm_ir::plan::{
    DataPlan, FilterOrigin, FilterPredicate, InputValue, Literal, NothingReason, QueryPlan,
};
use rfm_ir::semantic::{FilterKind, SemanticModel};
use rfm_ir::workbook::Workbook;
use rfm_ir::workbook::kind::ACTION;
use rfm_pipeline::scenario::{
    CaptureContext, apply, apply_capture, apply_inputs, apply_inputs_with, input_states,
};
use rfm_plan::{Deviation, NameMap, PlanOptions, plan};
use rfm_tableau::{Limits, extract, read};

const FIXTURE: &str = include_str!("../../plan/tests/fixtures/filters_variants.twb");

fn load() -> (Workbook, SemanticModel) {
    load_xml(&FIXTURE.replace("\r\n", "\n"))
}

fn load_xml(xml: &str) -> (Workbook, SemanticModel) {
    let raw = read(
        Cursor::new(xml.as_bytes()),
        "Filters.twb",
        &Limits::default(),
    )
    .unwrap();
    let workbook = extract(&raw).unwrap().workbook;
    let model = rfm_resolve::resolve(&workbook).model;
    (workbook, model)
}

fn planned(workbook: &Workbook, model: &SemanticModel) -> DataPlan {
    plan(
        model,
        &NameMap::synthetic(workbook),
        &PlanOptions::default(),
    )
    .plan
}

fn query<'p>(plan: &'p DataPlan, worksheet: &str) -> &'p QueryPlan {
    let sheet = plan
        .worksheets
        .iter()
        .find(|w| w.name == worksheet)
        .unwrap();
    sheet
        .query
        .as_ref()
        .unwrap_or_else(|| panic!("{worksheet} is not planned: {:?}", sheet.blockers))
}

/// A query's filters other than those of the action inputs the dashboard's actions add with
/// nothing selected (every worksheet of the fixture's dashboard has them).
fn own(q: &QueryPlan) -> Vec<&rfm_ir::plan::QueryFilter> {
    q.filters
        .iter()
        .filter(|f| f.filter.kind() != rfm_ir::semantic::ACTION_FILTER.as_str())
        .collect()
}

fn number(n: f64) -> NativeValue {
    NativeValue::Number(serde_json::Number::from_f64(n).unwrap())
}

fn range_step(
    worksheet: &str,
    field: &str,
    min: Option<NativeValue>,
    max: Option<NativeValue>,
    null_option: Option<RangeNullOption>,
) -> Step {
    Step::ApplyRangeFilter {
        worksheet: worksheet.into(),
        field: field.into(),
        min,
        max,
        null_option,
    }
}

fn real(value: &str) -> Literal {
    Literal::Real {
        value: value.to_owned(),
    }
}

fn range(min: &str, max: &str, keep_null: bool) -> FilterPredicate {
    FilterPredicate::Range {
        min: Some(real(min)),
        max: Some(real(max)),
        keep_null,
    }
}

#[test]
fn a_range_step_changes_a_shared_filter_on_every_worksheet_sharing_it() {
    let (workbook, model) = load();
    let before = planned(&workbook, &model);
    let step = range_step(
        "Shared Range One",
        "AVG(Amount)",
        Some(number(30.0)),
        Some(number(60.5)),
        None,
    );
    let after = planned(&workbook, &apply(&model, "s", &[step]).unwrap());
    for sheet in ["Shared Range One", "Shared Range Two"] {
        let m = &query(&after, sheet).measure_filters;
        assert_eq!(m.len(), 1, "{sheet}");
        assert_eq!(m[0].predicate, range("30.0", "60.5", false), "{sheet}");
        assert_eq!(m[0].origin, FilterOrigin::Scenario, "{sheet}");
    }
    // Another group on the same instance is another filter.
    assert_eq!(
        query(&after, "Unshared Range").measure_filters,
        query(&before, "Unshared Range").measure_filters
    );
    // The instance name names the filter as well.
    let step = range_step(
        "Unshared Range",
        "[avg:Amount:qk]",
        Some(number(1.0)),
        Some(number(2.0)),
        None,
    );
    let after = planned(&workbook, &apply(&model, "s", &[step]).unwrap());
    assert_eq!(
        query(&after, "Unshared Range").measure_filters[0].predicate,
        range("1.0", "2.0", false)
    );
    assert_eq!(
        query(&after, "Shared Range One").measure_filters,
        query(&before, "Shared Range One").measure_filters
    );
}

#[test]
fn a_range_step_keeps_or_sets_the_null_option() {
    let (workbook, model) = load();
    let run = |step: Step| planned(&workbook, &apply(&model, "s", &[step]).unwrap());
    let only = |plan: &DataPlan, sheet: &str| own(query(plan, sheet))[0].predicate.clone();

    let kept = run(range_step(
        "Range Or Null",
        "Rating",
        Some(number(2.0)),
        Some(number(3.0)),
        None,
    ));
    assert_eq!(only(&kept, "Range Or Null"), range("2.0", "3.0", true));
    let dropped = run(range_step(
        "Range Or Null",
        "Rating",
        Some(number(2.0)),
        Some(number(3.0)),
        Some(RangeNullOption::NonNullValues),
    ));
    assert_eq!(only(&dropped, "Range Or Null"), range("2.0", "3.0", false));
    let added = run(range_step(
        "Range Row",
        "Amount",
        Some(number(2.0)),
        Some(number(3.0)),
        Some(RangeNullOption::AllValues),
    ));
    assert_eq!(only(&added, "Range Row"), range("2.0", "3.0", true));
    let null = run(range_step(
        "Range Row",
        "Amount",
        None,
        None,
        Some(RangeNullOption::NullValues),
    ));
    assert_eq!(
        only(&null, "Range Row"),
        FilterPredicate::In {
            ranges: Vec::new(),
            values: vec![Literal::Null]
        }
    );
}

#[test]
fn a_categorical_step_names_a_date_part_as_tableau_does() {
    let (workbook, model) = load();
    let step = Step::ApplyCategoricalFilter {
        worksheet: "Member Range Year".into(),
        field: "YEAR(Sold On)".into(),
        values: vec![NativeValue::Number(2022.into())],
        mode: FilterUpdateMode::Replace,
        exclude: false,
    };
    let plan = planned(&workbook, &apply(&model, "s", &[step]).unwrap());
    let q = query(&plan, "Member Range Year");
    assert_eq!(own(q).len(), 1);
    assert_eq!(
        own(q)[0].predicate,
        FilterPredicate::In {
            ranges: Vec::new(),
            values: vec![Literal::Integer { value: 2022 }]
        }
    );
    assert_eq!(own(q)[0].origin, FilterOrigin::Scenario);

    // The harness passes values as text: the year written as text is the same member.
    let step = Step::ApplyCategoricalFilter {
        worksheet: "Member Range Year".into(),
        field: "YEAR(Sold On)".into(),
        values: vec![NativeValue::String("2022".into())],
        mode: FilterUpdateMode::Replace,
        exclude: false,
    };
    let plan = planned(&workbook, &apply(&model, "s", &[step]).unwrap());
    assert_eq!(
        own(query(&plan, "Member Range Year"))[0].predicate,
        FilterPredicate::In {
            ranges: Vec::new(),
            values: vec![Literal::Integer { value: 2022 }]
        }
    );

    // Clearing it removes it.
    let step = Step::ClearFilter {
        worksheet: "Member Range Year".into(),
        field: "YEAR(Sold On)".into(),
    };
    let plan = planned(&workbook, &apply(&model, "s", &[step]).unwrap());
    assert!(own(query(&plan, "Member Range Year")).is_empty());
}

#[test]
fn clearing_a_selection_follows_each_actions_clearing_option() {
    let (workbook, model) = load();
    let before = planned(&workbook, &model);
    let step = Step::ClearSelection {
        worksheet: "Source Filtered".into(),
    };
    let after = planned(&workbook, &apply(&model, "s", &[step]).unwrap());
    let only = |plan: &DataPlan, sheet: &str| own(query(plan, sheet))[0].clone();
    assert_eq!(
        only(&after, "Action Exclude All").predicate,
        FilterPredicate::Empty
    );
    assert_eq!(
        only(&after, "Action Exclude All").origin,
        FilterOrigin::Scenario
    );
    assert_eq!(
        only(&after, "Action Show All").predicate,
        FilterPredicate::All
    );
    // Keeping the last selection changes nothing.
    assert_eq!(
        only(&after, "Action Keep Filtered"),
        only(&before, "Action Keep Filtered")
    );
    // A saved selection of an action that shows all values when cleared no longer holds.
    assert_eq!(
        only(&after, "Saved Action Selection").predicate,
        FilterPredicate::All
    );
}

#[test]
fn a_selection_on_another_source_releases_an_action_filter_cleared_to_nothing() {
    let (workbook, mut model) = load();
    let ws = |model: &SemanticModel, name: &str| {
        model
            .worksheets
            .iter()
            .find(|w| w.name == name)
            .unwrap()
            .id
            .clone()
    };
    let (target, source) = (
        ws(&model, "Action Exclude All"),
        ws(&model, "Context Members"),
    );
    // The excluding action's field is built from two fields, as an action on every field of a
    // source showing two dimensions is.
    let area = model
        .fields
        .iter()
        .find(|f| f.name.trim_matches(['[', ']']) == "Area")
        .unwrap()
        .id
        .clone();
    let generated = model
        .fields
        .iter_mut()
        .find(|f| f.name.trim_matches(['[', ']']) == "Action (Channel)")
        .unwrap();
    generated.depends_on.push(area);
    // Another action, from a worksheet showing Channel, filters the same target on Channel.
    let mut other = model
        .actions
        .iter()
        .find(|a| a.name.contains("SHOW"))
        .unwrap()
        .clone();
    other.id = NodeId::root(ACTION, "Other");
    other.name = "Other".into();
    other.sources = vec![source];
    other.targets = vec![target];
    other.dashboard_target = false;
    other.filters = Vec::new();
    model.actions.push(other);
    model.actions.sort_by(|a, b| a.id.cmp(&b.id));

    let clear = Step::ClearSelection {
        worksheet: "Source Filtered".into(),
    };
    let select = Step::SelectMarks {
        worksheet: "Context Members".into(),
        field: "Channel".into(),
        values: vec![NativeValue::String("Web".into())],
        mode: rfm_ir::oracle::SelectionMode::Replace,
    };
    let state: EffectiveState = serde_json::from_value(serde_json::json!({
        "activeSheet": "Board",
        "parameters": [],
        "selections": [{ "worksheet": "Context Members", "tables": [{
            "columns": [
                { "fieldName": "Channel", "fieldId": "[federated.shop].[none:Channel:nk]", "dataType": "string" },
                { "fieldName": "SUM(Amount)", "fieldId": "[federated.shop].[sum:Amount:qk]", "dataType": "float" },
            ],
            "rows": [[{ "value": "Web", "formatted": "Web" }, { "value": 1.5, "formatted": "1.5" }]],
        }] }],
    }))
    .unwrap();
    let run = |steps: Vec<Step>, deviation| {
        let applied =
            rfm_pipeline::scenario::apply_captured(&model, "s", &steps, Some(&state), deviation)
                .unwrap();
        planned(&workbook, &applied)
    };
    let predicates = |plan: &DataPlan| -> Vec<FilterPredicate> {
        own(query(plan, "Action Exclude All"))
            .iter()
            .map(|f| f.predicate.clone())
            .collect()
    };
    // Cleared, it keeps no row although its field is built from two fields: no value is tested.
    assert_eq!(
        predicates(&run(vec![clear.clone()], None)),
        [FilterPredicate::Empty]
    );
    // The other source's selection writes Channel there and releases it (rule K2).
    let web = FilterPredicate::In {
        ranges: Vec::new(),
        values: vec![text("Web")],
    };
    assert_eq!(
        predicates(&run(vec![clear.clone(), select.clone()], None)),
        std::slice::from_ref(&web)
    );
    // Without the release, the cleared filter stays beside the selection's.
    let mut kept = predicates(&run(
        vec![clear, select],
        Some(Deviation::FiltersAccumulate),
    ));
    kept.sort_by_key(|p| p == &web);
    assert_eq!(kept, [FilterPredicate::Empty, web]);
}

#[test]
fn steps_a_filter_cannot_take_are_refused() {
    let (_, model) = load();
    let refused = |step: Step| apply(&model, "s", &[step]).unwrap_err().reason;
    let bounded = |sheet: &str, field: &str, min: NativeValue| {
        range_step(sheet, field, Some(min), Some(number(9.0)), None)
    };
    assert!(
        refused(range_step(
            "Range Row",
            "Amount",
            Some(number(1.0)),
            None,
            None
        ))
        .contains("both bounds")
    );
    assert!(
        refused(bounded(
            "Range Row",
            "Amount",
            NativeValue::String("1".into())
        ))
        .contains("cannot bound")
    );
    assert!(refused(bounded("Range Non Null", "Rating", number(1.0))).contains("null option"));
    assert!(refused(bounded("Null Include", "Line", number(1.0))).contains("not a range"));
    assert!(refused(bounded("Area Free", "Amount", number(1.0))).contains("no worksheet"));
    assert!(refused(bounded("Null Include", "Amount", number(1.0))).contains("no filter"));
    let categorical = Step::ApplyCategoricalFilter {
        worksheet: "Range Row".into(),
        field: "Amount".into(),
        values: vec![number(1.0)],
        mode: FilterUpdateMode::Replace,
        exclude: false,
    };
    assert!(refused(categorical).contains("not categorical"));
    let select = Step::SelectMarks {
        worksheet: "Source Filtered".into(),
        field: "Area".into(),
        values: vec![NativeValue::String("North".into())],
        mode: rfm_ir::oracle::SelectionMode::Replace,
    };
    assert!(refused(select).contains("no captured state"));
}

fn text(value: &str) -> Literal {
    Literal::String {
        value: value.to_owned(),
    }
}

/// Marks selected on the source worksheet as it is (Area by an aggregate), as the capture
/// reports them.
fn areas(rows: &[Option<&str>]) -> rfm_ir::oracle::EffectiveState {
    let table = serde_json::json!({
        "columns": [
            { "fieldName": "Area", "fieldId": "[federated.shop].[none:Area:nk]", "dataType": "string" },
            { "fieldName": "SUM(Amount)", "fieldId": "[federated.shop].[sum:Amount:qk]", "dataType": "float" },
        ],
        "rows": rows.iter().map(|area| serde_json::json!([
            { "value": area, "formatted": area.unwrap_or("Null") }, { "value": 1.5, "formatted": "1.5" },
        ])).collect::<Vec<_>>(),
    });
    serde_json::from_value(serde_json::json!({
        "activeSheet": "Board",
        "parameters": [],
        "selections": [{ "worksheet": "Source Filtered", "tables": [table] }],
    }))
    .unwrap()
}

/// Marks selected on the source worksheet, as the capture reports them: two panes (a dual
/// axis repeats a mark), with an aggregate and Measure Names beside the dimensions.
fn selected(rows: &[(&str, Option<&str>)]) -> rfm_ir::oracle::EffectiveState {
    let cell =
        |v: Option<&str>| serde_json::json!({ "value": v, "formatted": v.unwrap_or("Null") });
    let table = serde_json::json!({
        "columns": [
            { "fieldName": "Area", "fieldId": "[federated.shop].[none:Area:nk]", "dataType": "string" },
            { "fieldName": "SUM(Amount)", "fieldId": "[federated.shop].[sum:Amount:qk]", "dataType": "float" },
            { "fieldName": "Measure Names", "fieldId": "[federated.shop].[:Measure Names]", "dataType": "string" },
            { "fieldName": "Channel", "fieldId": "[federated.shop].[none:Channel:nk]", "dataType": "string" },
        ],
        "rows": rows.iter().map(|(area, channel)| serde_json::json!([
            cell(Some(area)), { "value": 1.5, "formatted": "1.5" }, cell(Some("SUM(Amount)")), cell(*channel),
        ])).collect::<Vec<_>>(),
    });
    serde_json::from_value(serde_json::json!({
        "activeSheet": "Board",
        "parameters": [],
        "selections": [{ "worksheet": "Source Filtered", "tables": [table.clone(), table] }],
    }))
    .unwrap()
}

fn select_step() -> Step {
    Step::SelectMarks {
        worksheet: "Source Filtered".into(),
        field: "Area".into(),
        values: vec![NativeValue::String("North".into())],
        mode: rfm_ir::oracle::SelectionMode::Replace,
    }
}

fn captured(steps: Vec<Step>, state: EffectiveState) -> ScenarioCapture {
    ScenarioCapture {
        id: "s".into(),
        steps,
        failure: None,
        step_effects: Vec::new(),
        state,
        sheets: Vec::new(),
        timings: Default::default(),
    }
}

fn enclosing_capture(
    default: EffectiveState,
    scenarios: impl IntoIterator<Item = ScenarioCapture>,
) -> OracleCapture {
    let mut default = captured(Vec::new(), default);
    default.id = "default".into();
    serde_json::from_value(serde_json::json!({
        "schemaVersion": ORACLE_SCHEMA_VERSION,
        "source": {
            "viewUrl": "https://example.invalid/views/Filters/Board", "workbook": "Filters",
            "initialSheet": "Board", "publishedSheets": [], "viewport": { "width": 800, "height": 600 },
        },
        "provenance": Provenance::default(),
        "timings": CaptureTimings::default(),
        "parameters": [],
        "scenarios": std::iter::once(default).chain(scenarios).collect::<Vec<_>>(),
    }))
    .unwrap()
}

#[test]
fn clearing_an_unselected_source_after_selecting_another_source_changes_nothing() {
    let (workbook, mut model) = load();
    let b = model
        .worksheets
        .iter()
        .find(|w| w.name == "Range Non Null")
        .unwrap();
    model
        .actions
        .iter_mut()
        .find(|a| a.name.contains("SHOW"))
        .unwrap()
        .sources
        .push(b.id.clone());
    let saved = planned(&workbook, &model);
    let enclosing = enclosing_capture(EffectiveState::default(), []);
    let context = CaptureContext::new(Some(&enclosing), &[]);
    let state = selected(&[("North", Some("Web"))]);
    let mut capture = captured(vec![select_step()], state);
    let selection = apply_capture(&model, &saved.inputs, &capture, &context, None).unwrap();
    capture.steps.push(Step::ClearSelection {
        worksheet: b.name.clone(),
    });
    let after_clear = apply_capture(&model, &saved.inputs, &capture, &context, None).unwrap();
    assert_eq!(after_clear.state, selection.state);
    assert_eq!(after_clear.rewritten, selection.rewritten);
    assert_eq!(after_clear.rewritten_targets, selection.rewritten_targets);
    assert_eq!(
        planned(&workbook, &after_clear.model),
        planned(&workbook, &selection.model)
    );
}

#[test]
fn a_first_clear_applies_only_to_a_selection_held_in_the_default() {
    let (workbook, model) = load();
    let saved = planned(&workbook, &model);
    let worksheet = "Source Filtered";
    let capture = captured(
        vec![Step::ClearSelection {
            worksheet: worksheet.into(),
        }],
        EffectiveState::default(),
    );
    let held = enclosing_capture(selected(&[("North", Some("Web"))]), []);
    let applies = apply_capture(
        &model,
        &[],
        &capture,
        &CaptureContext::new(Some(&held), &[]),
        None,
    )
    .unwrap();
    assert_eq!(applies.rewritten, [0]);
    assert_eq!(
        own(query(
            &planned(&workbook, &applies.model),
            "Action Exclude All"
        ))[0]
            .predicate,
        FilterPredicate::Empty
    );
    let empty = enclosing_capture(EffectiveState::default(), []);
    let no_op = apply_capture(
        &model,
        &[],
        &capture,
        &CaptureContext::new(Some(&empty), &[]),
        None,
    )
    .unwrap();
    assert!(no_op.rewritten.is_empty());
    assert!(no_op.state.is_empty());
    assert_eq!(planned(&workbook, &no_op.model), saved);
}

#[test]
fn fixture_input_states_and_scenario_planning_clear_the_same_default_selection() {
    let (workbook, mut model) = load();
    let worksheet = |name| {
        model
            .worksheets
            .iter()
            .find(|w| w.name == name)
            .unwrap()
            .id
            .clone()
    };
    let target = worksheet("Range Row");
    let other_source = worksheet("Range Non Null");
    model.actions.retain(|a| a.name.contains("SHOW"));
    model.actions[0].targets = vec![target];
    let action_id = model.actions[0].id.clone();
    let saved_filters: BTreeSet<_> = model
        .filters
        .iter()
        .filter(|f| f.drivers.actions.contains(&action_id))
        .map(|f| f.id.clone())
        .chain(model.actions[0].filters.drain(..))
        .collect();
    model.filters.retain(|f| !saved_filters.contains(&f.id));
    for worksheet in &mut model.worksheets {
        worksheet.filters.retain(|id| !saved_filters.contains(id));
    }
    let saved = planned(&workbook, &model);
    model.actions[0].sources.push(other_source);
    let id = "action:actfilter:Range Row/Action1_SHOW";
    let inputs = [saved.inputs.iter().find(|i| i.id() == id).unwrap().clone()];

    let clear = |id: &str, worksheet: &str| {
        let mut scenario = captured(
            vec![Step::ClearSelection {
                worksheet: worksheet.into(),
            }],
            EffectiveState::default(),
        );
        scenario.id = id.into();
        scenario
    };
    let capture = enclosing_capture(
        selected(&[("North", Some("Web"))]),
        [
            clear("clear-other", "Range Non Null"),
            clear("clear-held", "Source Filtered"),
        ],
    );
    let context = CaptureContext::new(Some(&capture), &[]);
    let apply = |i| apply_capture(&model, &inputs, &capture.scenarios[i], &context, None).unwrap();
    let states = input_states(&model, &inputs, &[], &capture, |_| true);

    assert!(apply(1).state.is_empty());
    assert_eq!(states[1].1, states[0].1);
    let cleared = apply(2);
    assert_eq!(
        cleared.state.get(id),
        Some(&InputValue::Filter(FilterPredicate::All))
    );
    assert_eq!(states[2].1.as_ref().unwrap(), &cleared.state);
}

#[test]
fn a_selection_filters_each_target_to_the_selected_marks_tuples() {
    let (workbook, model) = load();
    let state = selected(&[
        ("North", Some("Web")),
        ("South", Some("Web")),
        ("North", Some("Shop")),
    ]);
    let run = |deviation: Option<rfm_plan::Deviation>, steps: &[Step]| {
        let model =
            rfm_pipeline::scenario::apply_captured(&model, "s", steps, Some(&state), deviation)
                .unwrap();
        plan(
            &model,
            &NameMap::synthetic(&workbook),
            &PlanOptions {
                deviation,
                ..PlanOptions::default()
            },
        )
        .plan
    };
    let selections = |plan: &DataPlan, sheet: &str| -> Vec<FilterPredicate> {
        query(plan, sheet)
            .filters
            .iter()
            .filter(|f| f.origin == FilterOrigin::Scenario)
            .map(|f| f.predicate.clone())
            .collect()
    };
    let after = run(None, &[select_step()]);
    let rows = |pairs: &[(&str, &str)]| -> Vec<Vec<Literal>> {
        pairs.iter().map(|(a, c)| vec![text(a), text(c)]).collect()
    };
    let FilterPredicate::Tuples {
        with,
        rows: kept,
        exclude: false,
    } = &selections(&after, "Action Show All")[0]
    else {
        panic!("not tuples: {:?}", selections(&after, "Action Show All"));
    };
    assert_eq!(with.len(), 1);
    // The marks' tuples, each once, never the product of the fields' values.
    assert_eq!(
        *kept,
        rows(&[("North", "Shop"), ("North", "Web"), ("South", "Web")])
    );
    // Each of the source's four actions filters every target, replacing the filter it held;
    // a target without a saved filter gets one.
    assert_eq!(selections(&after, "Action Show All").len(), 4);
    assert_eq!(selections(&after, "Range Row").len(), 4);
    assert_eq!(
        query(&after, "Action Show All").filters.len(),
        4,
        "the action's saved filter is replaced"
    );
    // The source of a dashboard-target action is not filtered.
    assert!(selections(&after, "Source Filtered").is_empty());
    let dax = rfm_plan::dax::query(query(&after, "Action Show All")).unwrap();
    assert!(
        dax.contains(
            "TREATAS({(\"North\", \"Shop\"), (\"North\", \"Web\"), (\"South\", \"Web\")}, \
             'Shop'[Area], 'Shop'[Channel])"
        ),
        "{dax}"
    );

    // An earlier selection that a later step clears has no effect of its own.
    let cleared = run(
        None,
        &[
            select_step(),
            Step::ClearSelection {
                worksheet: "Source Filtered".into(),
            },
        ],
    );
    assert!(
        selections(&cleared, "Range Row").is_empty(),
        "{:?}",
        selections(&cleared, "Range Row")
    );

    // The teeth.
    let independent = run(
        Some(rfm_plan::Deviation::ActionTuplesIndependent),
        &[select_step()],
    );
    let FilterPredicate::Tuples { rows: product, .. } =
        &selections(&independent, "Action Show All")[0]
    else {
        panic!("not tuples");
    };
    assert_eq!(product.len(), 4);
    let first = run(
        Some(rfm_plan::Deviation::ActionFieldsFirstOnly),
        &[select_step()],
    );
    assert_eq!(
        selections(&first, "Action Show All")[0],
        FilterPredicate::In {
            ranges: Vec::new(),
            values: vec![text("North"), text("South")]
        }
    );
    let source = run(
        Some(rfm_plan::Deviation::ActionSourceFiltered),
        &[select_step()],
    );
    assert_eq!(selections(&source, "Source Filtered").len(), 4);
}

#[test]
fn a_click_does_not_fire_an_action_whose_activation_type_is_not_written() {
    let fixture = FIXTURE.replace("\r\n", "\n");
    let typed = "<action caption='Action1_SHOW' name='[Action1_SHOW]'>\n      \
                 <activation auto-clear='true' type='on-select' />";
    assert_eq!(fixture.matches(typed).count(), 1);
    let with = |activation: &str| {
        load_xml(&fixture.replace(
            typed,
            &format!(
                "<action caption='Action1_SHOW' name='[Action1_SHOW]'>\n      \
                 <activation auto-clear='true'{activation} />"
            ),
        ))
    };
    let state = selected(&[("North", Some("Web"))]);
    let clear = Step::ClearSelection {
        worksheet: "Source Filtered".into(),
    };
    let run = |(workbook, model): &(Workbook, SemanticModel), steps: &[Step]| {
        let model =
            rfm_pipeline::scenario::apply_captured(model, "s", steps, Some(&state), None).unwrap();
        planned(workbook, &model)
    };
    let unwritten = with("");
    assert_eq!(unwritten.1.actions[0].activation, None);
    let hover = with(" type='on-hover'");
    let select = with(" type='on-select'");
    for steps in [
        vec![select_step()],
        vec![clear.clone()],
        vec![select_step(), clear],
    ] {
        let after = run(&unwritten, &steps);
        // The click fires the three typed actions and not the untyped one, as for one on hover.
        assert_eq!(after, run(&hover, &steps), "{steps:?}");
        assert_ne!(after, run(&select, &steps), "{steps:?}");
    }
    let after = run(&unwritten, &[select_step()]);
    let scenario = query(&after, "Range Row")
        .filters
        .iter()
        .filter(|f| f.origin == FilterOrigin::Scenario)
        .count();
    assert_eq!(scenario, 3);
}

#[test]
fn a_selected_mark_with_a_null_blocks_its_targets() {
    let (workbook, model) = load();
    let state = selected(&[("North", None)]);
    let model =
        rfm_pipeline::scenario::apply_captured(&model, "s", &[select_step()], Some(&state), None)
            .unwrap();
    let plan = planned(&workbook, &model);
    let sheet = plan
        .worksheets
        .iter()
        .find(|w| w.name == "Range Row")
        .unwrap();
    assert!(sheet.query.is_none());
    assert!(
        sheet
            .blockers
            .iter()
            .any(|b| b.construct == "actionFilter" && b.message.contains("null")),
        "{:?}",
        sheet.blockers
    );
}

#[test]
fn a_selected_mark_from_a_pane_without_the_actions_field_is_unserved_by_name() {
    let (_, model) = load();
    let mut state = selected(&[("North", Some("Web"))]);
    // The second pane shows Area alone (the hole of a donut shows no dimension at all).
    let pane = &mut state.selections[0].tables[1];
    pane.columns.truncate(2);
    for row in &mut pane.rows {
        row.truncate(2);
    }
    let error =
        rfm_pipeline::scenario::apply_captured(&model, "s", &[select_step()], Some(&state), None)
            .unwrap_err();
    assert!(
        error.reason.contains("selectionFieldAbsent") && error.reason.contains("none:Channel:nk"),
        "{error:?}"
    );
}

#[test]
fn a_filter_step_on_a_controls_filter_sets_the_controls_input() {
    let (workbook, model) = load();
    let saved = planned(&workbook, &model);
    let id = "control:filter:Control All/1";
    let step = Step::ApplyCategoricalFilter {
        worksheet: "Control All".into(),
        field: "Channel".into(),
        values: vec![
            NativeValue::String("Web".into()),
            NativeValue::String("Shop".into()),
        ],
        mode: FilterUpdateMode::Replace,
        exclude: false,
    };
    let kept = FilterPredicate::In {
        ranges: Vec::new(),
        values: vec![text("Shop"), text("Web")],
    };
    let applied = apply_inputs(
        &model,
        &saved.inputs,
        "s",
        std::slice::from_ref(&step),
        None,
        None,
    )
    .unwrap();
    assert!(applied.rewritten.is_empty());
    assert_eq!(
        applied.state.get(id),
        Some(&InputValue::Filter(kept.clone()))
    );
    // The scenario's plan reads the same input, in the state the step set.
    let after = planned(&workbook, &applied.model);
    let filter = own(query(&after, "Control All"))[0];
    assert_eq!(filter.input.as_ref().map(|i| i.id.as_str()), Some(id));
    assert_eq!(filter.predicate, kept);
    assert_eq!(filter.origin, FilterOrigin::Control);
    // Clearing the filter sets the state that keeps every row.
    let clear = Step::ClearFilter {
        worksheet: "Control All".into(),
        field: "Channel".into(),
    };
    let cleared = apply_inputs(
        &model,
        &saved.inputs,
        "s",
        &[step.clone(), clear],
        None,
        None,
    )
    .unwrap();
    assert!(cleared.rewritten.is_empty());
    assert_eq!(
        cleared.state.get(id),
        Some(&InputValue::Filter(FilterPredicate::All))
    );
    // Without the plan's inputs the step rewrites the filter, which no input sets any more.
    let rewritten = apply_inputs(&model, &[], "s", &[step], None, None).unwrap();
    assert_eq!(rewritten.rewritten, vec![0]);
    assert!(rewritten.state.is_empty());
    // It names the worksheets whose filters it rewrote, and only those.
    let control_all = model
        .worksheets
        .iter()
        .find(|w| w.name == "Control All")
        .map(|w| w.id.clone())
        .unwrap();
    assert_eq!(rewritten.rewritten_targets[&0], vec![control_all]);
    let after = planned(&workbook, &rewritten.model);
    let filter = own(query(&after, "Control All"))[0];
    assert!(filter.input.is_none());
    assert_eq!(filter.origin, FilterOrigin::Scenario);
}

#[test]
fn a_selection_sets_each_action_inputs_state_and_the_module_renders_the_plan() {
    use rfm_plan::template::{self, Rendering};
    let (workbook, mut model) = load();
    // The two actions of the source that show all values or keep the selection, on one target
    // that saved no filter for them: every filter the selection sets is an action input's.
    let target = model
        .worksheets
        .iter()
        .find(|w| w.name == "Range Row")
        .unwrap()
        .id
        .clone();
    model
        .actions
        .retain(|a| a.name.contains("SHOW") || a.name.contains("KEEP"));
    for action in &mut model.actions {
        action.targets = vec![target.clone()];
    }
    assert_eq!(model.actions.len(), 2);
    let saved = planned(&workbook, &model);
    let id = "action:actfilter:Range Row/Action1_SHOW";
    assert!(
        saved
            .inputs
            .iter()
            .any(|i| matches!(i, rfm_ir::plan::PlanInput::Filter { id: i, .. } if i == id)),
        "{:?}",
        saved.inputs
    );
    // The source shows Area alone: the marks' tuples are of Area.
    let state = areas(&[Some("South"), Some("North"), Some("North")]);
    let applied = apply_inputs(
        &model,
        &saved.inputs,
        "s",
        &[select_step()],
        Some(&state),
        None,
    )
    .unwrap();
    // Every target's filter is an action input: nothing is rewritten.
    assert!(applied.rewritten.is_empty(), "{:?}", applied.rewritten);
    let kept = FilterPredicate::In {
        ranges: Vec::new(),
        values: vec![text("North"), text("South")],
    };
    assert_eq!(
        applied.state.get(id),
        Some(&InputValue::Filter(kept.clone()))
    );
    // The scenario's plan reads the input in that state, and the saved state's module renders
    // that plan's text.
    let after = planned(&workbook, &applied.model);
    let sheet = |plan: &DataPlan| {
        plan.worksheets
            .iter()
            .find(|w| w.name == "Range Row")
            .unwrap()
            .clone()
    };
    let filter = query(&after, "Range Row")
        .filters
        .iter()
        .find(|f| f.input.as_ref().is_some_and(|i| i.id == id))
        .unwrap()
        .clone();
    assert_eq!(filter.predicate, kept);
    let module = sheet(&saved).module.unwrap();
    let rendered = |applied: &rfm_pipeline::scenario::Applied| {
        let st =
            template::state_with(&applied.model, &saved.inputs, &module, &applied.state).unwrap();
        template::render(&saved.inputs, &module, &st).unwrap()
    };
    assert_eq!(
        rendered(&applied),
        Rendering::Query(rfm_plan::dax::query(query(&after, "Range Row")).unwrap())
    );

    // A selected mark with a null is unserved, before any text.
    let with_null = areas(&[Some("North"), None]);
    let applied = apply_inputs(
        &model,
        &saved.inputs,
        "s",
        &[select_step()],
        Some(&with_null),
        None,
    )
    .unwrap();
    assert_eq!(
        rendered(&applied),
        Rendering::Unserved(vec!["actionFilter".to_owned()])
    );

    // Clearing the selection sets the state the action's clearing rule keeps.
    let clear = Step::ClearSelection {
        worksheet: "Source Filtered".into(),
    };
    let cleared = apply_inputs(
        &model,
        &saved.inputs,
        "s",
        &[select_step(), clear],
        Some(&state),
        None,
    )
    .unwrap();
    assert_eq!(
        cleared.state.get(id),
        Some(&InputValue::Filter(FilterPredicate::All))
    );

    // Without the plan's inputs the selection rewrites the targets' filters, as before.
    let rewritten = apply_inputs(&model, &[], "s", &[select_step()], Some(&state), None).unwrap();
    assert_eq!(rewritten.rewritten, vec![0]);
    assert!(rewritten.state.is_empty());
    // It names the worksheets it rewrote, so that a render can tell whether a module reads them.
    let targets = &rewritten.rewritten_targets[&0];
    assert!(!targets.is_empty());
    assert!(
        targets
            .iter()
            .all(|t| model.worksheets.iter().any(|w| w.id == *t))
    );
    // A rewrite of worksheets nothing shows changes nothing shown; of a shown one, it does.
    assert_eq!(rewritten.first_rewrite_of(|_| false), None);
    assert_eq!(rewritten.first_rewrite_of(|t| *t == target), Some(0));
}

/// A target can keep a filter on a generated action field left from the action's earlier
/// fields, beside the filter on its current one (here `Action Show All` keeps
/// `Action (Channel)` for `Action1_SHOW`, whose source shows Area). The planner reads the stale
/// filter at its saved state, as one the action does not set; a selection sets the input of the
/// current filter and does not rewrite the target, so that a module renders it.
#[test]
fn a_selection_sets_the_current_action_input_beside_a_stale_filter_of_the_action() {
    let current = "<filter class='categorical' column='[federated.shop].[Action (Area)]'>
            <groupfilter function='level-members' level='[Area]' user:ui-action-filter='[Action1_SHOW]' user:ui-enumeration='all' user:ui-marker='enumerate' />
          </filter>";
    let stale = "
          <filter class='categorical' column='[federated.shop].[Action (Channel)]'>
            <groupfilter function='level-members' level='[Channel]' user:ui-action-filter='[Action1_SHOW]' user:ui-enumeration='all' user:ui-marker='enumerate' />
          </filter>";
    let xml = FIXTURE
        .replace("\r\n", "\n")
        .replacen(current, &format!("{current}{stale}"), 1);
    assert_ne!(xml, FIXTURE.replace("\r\n", "\n"));
    let raw = read(
        Cursor::new(xml.as_bytes()),
        "Filters.twb",
        &Limits::default(),
    )
    .unwrap();
    let workbook = extract(&raw).unwrap().workbook;
    let model = rfm_resolve::resolve(&workbook).model;
    let target = model
        .worksheets
        .iter()
        .find(|w| w.name == "Action Show All")
        .unwrap()
        .id
        .clone();
    let stale_filter = model
        .filters
        .iter()
        .find(|f| {
            f.field
                .field
                .as_ref()
                .is_some_and(|id| id.as_str().ends_with("Action (Channel)"))
                && matches!(&f.scope, rfm_ir::semantic::FilterScope::Worksheet { worksheet } if *worksheet == target)
        })
        .unwrap();
    assert!(rfm_plan::template::stale_action_filter(
        &model,
        stale_filter
    ));
    let saved = planned(&workbook, &model);
    let module = saved
        .worksheets
        .iter()
        .find(|w| w.name == "Action Show All")
        .and_then(|w| w.module.clone())
        .unwrap();
    let id = module
        .inputs
        .iter()
        .map(|u| u.input.clone())
        .find(|i| i.starts_with("action:filter:Action Show All/"))
        .unwrap_or_else(|| panic!("{:?}", module.inputs));
    let state = areas(&[Some("North")]);
    let applied = apply_inputs(
        &model,
        &saved.inputs,
        "s",
        &[select_step()],
        Some(&state),
        None,
    )
    .unwrap();
    assert_eq!(
        applied.state.get(&id),
        Some(&InputValue::Filter(FilterPredicate::In {
            ranges: Vec::new(),
            values: vec![text("North")],
        }))
    );
    assert!(
        applied
            .rewritten_targets
            .get(&0)
            .is_none_or(|targets| !targets.contains(&target)),
        "{:?}",
        applied.rewritten_targets
    );
}

/// An action on all fields whose source shows a date part (here the month of `Sold On`) sets
/// its target's input to the selected parts, as integers, when the plan has that input (rule
/// A5); without the plan's inputs the selection rewrites the target's filter on the same part,
/// not on the date itself.
#[test]
fn a_selection_of_a_date_part_sets_the_action_input_to_the_parts() {
    let fixture = FIXTURE.replace("\r\n", "\n");
    let from = fixture.find("<worksheet name='Source Filtered'>").unwrap();
    let to = from + fixture[from..].find("</worksheet>").unwrap();
    let source = fixture[from..to]
        .replacen(
            "<column aggregation='Sum'",
            "<column datatype='date' name='[Sold On]' role='dimension' type='ordinal' />
            <column-instance column='[Sold On]' derivation='Month' name='[mn:Sold On:ok]' pivot='key' type='ordinal' />
            <column aggregation='Sum'",
            1,
        )
        .replacen(
            "<rows>[federated.shop].[none:Area:nk]</rows>",
            "<rows>[federated.shop].[mn:Sold On:ok]</rows>",
            1,
        );
    let mut xml = fixture.clone();
    xml.replace_range(from..to, &source);
    assert_ne!(xml, fixture);
    let (workbook, mut model) = load_xml(&xml);
    let target = model
        .worksheets
        .iter()
        .find(|w| w.name == "Range Row")
        .unwrap()
        .id
        .clone();
    model.actions.retain(|a| a.name.contains("SHOW"));
    for action in &mut model.actions {
        action.targets = vec![target.clone()];
    }
    let saved = planned(&workbook, &model);
    let id = "action:actfilter:Range Row/Action1_SHOW";
    assert!(
        saved.inputs.iter().any(|i| i.id() == id),
        "{:?} {:?}",
        saved.inputs,
        saved.unserved_actions
    );
    let rows: Vec<_> = [3_i64, 5, 3]
        .iter()
        .map(|m| {
            serde_json::json!([
                { "value": m, "formatted": m.to_string() }, { "value": 1.5, "formatted": "1.5" },
            ])
        })
        .collect();
    let table = serde_json::json!({
        "columns": [
            { "fieldName": "MONTH(Sold On)", "fieldId": "[federated.shop].[mn:Sold On:ok]", "dataType": "integer" },
            { "fieldName": "SUM(Amount)", "fieldId": "[federated.shop].[sum:Amount:qk]", "dataType": "float" },
        ],
        "rows": rows,
    });
    let state: rfm_ir::oracle::EffectiveState = serde_json::from_value(serde_json::json!({
        "activeSheet": "Board",
        "parameters": [],
        "selections": [{ "worksheet": "Source Filtered", "tables": [table] }],
    }))
    .unwrap();
    let step = Step::SelectMarks {
        worksheet: "Source Filtered".into(),
        field: "MONTH(Sold On)".into(),
        values: vec![number(3.0)],
        mode: rfm_ir::oracle::SelectionMode::Replace,
    };
    let applied = apply_inputs(
        &model,
        &saved.inputs,
        "s",
        std::slice::from_ref(&step),
        Some(&state),
        None,
    )
    .unwrap();
    assert!(applied.rewritten.is_empty(), "{:?}", applied.rewritten);
    assert_eq!(
        applied.state.get(id),
        Some(&InputValue::Filter(FilterPredicate::In {
            ranges: Vec::new(),
            values: vec![Literal::Integer { value: 3 }, Literal::Integer { value: 5 }],
        }))
    );
    // Without the plan's inputs the selection rewrites the target's filter on the same month
    // part of the field, not on the date itself.
    let rewritten = apply_inputs(&model, &[], "s", &[step], Some(&state), None).unwrap();
    assert_eq!(rewritten.rewritten, vec![0]);
    let after = planned(&workbook, &rewritten.model);
    let dax = rfm_plan::dax::query(query(&after, "Range Row")).unwrap();
    assert!(
        dax.contains("TREATAS({3, 5}, 'Shop'[Sold On (Month)])"),
        "{dax}"
    );
}

const MORE: &str = include_str!("../../plan/tests/fixtures/filters_more.twb");

/// The fixture's worksheet of Measure Values over two measures, alone in a workbook whose data
/// source keeps only its columns: no calculation, so that every measure the control lists is
/// one of its columns. Its top-N filter on the dimension is cut, so that it plans in the saved
/// state. The control's list is derived as Tableau records it: no declared default aggregation,
/// and each numeric record aggregating by `Sum`.
fn measure_values() -> (Workbook, SemanticModel) {
    measure_values_shown(false)
}

/// [`measure_values`], with the filter on Measure Names shown as a control when `control`.
fn measure_values_shown(control: bool) -> (Workbook, SemanticModel) {
    load_xml(&measure_values_xml(control))
}

fn measure_values_xml(control: bool) -> String {
    let xml = MORE
        .replace("\r\n", "\n")
        .replace("<column aggregation='Sum' ", "<column ")
        .replace(
            "<local-type>real</local-type>",
            "<local-type>real</local-type><aggregation>Sum</aggregation>",
        )
        .replace(
            "<local-type>integer</local-type>",
            "<local-type>integer</local-type><aggregation>Sum</aggregation>",
        );
    let calcs = xml.find("<column caption='Ratio'").unwrap();
    let extract = xml.find("<extract ").unwrap();
    let sheets = xml.find("<worksheets>").unwrap();
    let start = xml.find("<worksheet name='Top By Measure Value'>").unwrap();
    let top = start
        + xml[start..]
            .find("<filter class='categorical' column='[federated.shop].[none:Client:nk]'>")
            .unwrap();
    let end = top + xml[top..].find("</filter>").unwrap() + "</filter>".len();
    let close = end + xml[end..].find("</worksheet>").unwrap() + "</worksheet>".len();
    let window = if control {
        "<window class='worksheet' name='Top By Measure Value'><cards><edge name='right'><strip \
         size='160'><card mode='checklist' param='[federated.shop].[:Measure Names]' \
         type='filter' /></strip></edge></cards></window>"
    } else {
        "<window class='worksheet' name='Top By Measure Value' />"
    };
    format!(
        "{}{}<worksheets>\n{}{}\n</worksheets>\n<windows>\n{window}\n</windows>\n</workbook>\n",
        &xml[..calcs],
        &xml[extract..sheets],
        &xml[start..top],
        &xml[end..close],
    )
}

fn wired_measure_names() -> (Workbook, SemanticModel, DataPlan) {
    let columns = "<column caption='Spare' datatype='real' name='[ZSpare]' role='measure' type='quantitative' />\
        <column caption='Orders' datatype='table' name='[__tableau_internal_object_id__].[Orders_0A1B2C3D]' role='measure' type='quantitative' hidden='true' />";
    let record = "<metadata-record class='column'><remote-name>ZSpare</remote-name>\
        <local-name>[ZSpare]</local-name><parent-name>[Extract]</parent-name>\
        <local-type>real</local-type><aggregation>Sum</aggregation></metadata-record>";
    let graph = "<object-graph><objects><object caption='Orders' id='Orders_0A1B2C3D'>\
        <properties context=''><relation connection='db.one' name='Orders' table='[dbo].[Orders]' type='table' />\
        </properties></object></objects></object-graph>";
    let xml = measure_values_xml(true)
        .replace("<extract count=", &format!("{columns}<extract count="))
        .replace(
            "</metadata-records>",
            &format!("{record}</metadata-records>"),
        )
        .replace("</extract>", &format!("</extract>{graph}"));
    let (workbook, model) = load_xml(&xml);
    let saved = planned(&workbook, &model);
    (workbook, model, saved)
}

fn measure_names_step(mode: FilterUpdateMode, labels: &[&str]) -> Step {
    Step::ApplyCategoricalFilter {
        worksheet: "Top By Measure Value".into(),
        field: "Measure Names".into(),
        values: labels
            .iter()
            .map(|l| NativeValue::String((*l).into()))
            .collect(),
        mode,
        exclude: false,
    }
}

#[test]
fn a_wired_measure_names_step_uses_the_current_input_and_records_its_last_setter() {
    let (workbook, model, saved) = wired_measure_names();
    let control = &sheet(&saved, "Top By Measure Value").controls[0];
    let id = control.input.as_deref().unwrap();
    let members = control.measures.as_deref().unwrap();
    let weird = "Weird \"w\" [z] 'q'";
    let predicate = |labels: &[&str]| {
        FilterPredicate::members(
            labels
                .iter()
                .map(|label| Literal::String {
                    value: members
                        .iter()
                        .find(|m| m.label == *label)
                        .unwrap()
                        .id
                        .clone(),
                })
                .collect(),
        )
    };
    let apply = |steps: &[Step]| {
        let applied =
            apply_inputs_with(&model, &workbook, &saved.inputs, "s", steps, None, None).unwrap();
        assert!(applied.rewritten.is_empty() && applied.rewritten_targets.is_empty());
        assert_eq!(
            applied.set_by.get(id),
            Some(&(steps.len() - 1, steps.last().unwrap().op()))
        );
        applied
    };
    let first = apply(&[measure_names_step(FilterUpdateMode::Add, &["Spare"])]);
    assert_eq!(
        first.state[id].predicate(),
        Some(&predicate(&["Amount", "Spare", "Units"]))
    );
    let original = model
        .filters
        .iter()
        .find(|f| f.id == control.filter)
        .unwrap();
    let changed = first
        .model
        .filters
        .iter()
        .find(|f| f.id == control.filter)
        .unwrap();
    assert_eq!(changed.saved.as_ref(), Some(&original.kind));
    let replanned = planned(&workbook, &first.model);
    let state_plan = query(&replanned, "Top By Measure Value")
        .measure_names
        .as_ref()
        .unwrap();
    let rfm_ir::plan::MeasureNamesWiring::Input {
        predicate: actual, ..
    } = &state_plan.wiring
    else {
        panic!("this control is not wired");
    };
    assert_eq!(actual, &predicate(&["Amount", "Spare", "Units"]));

    let after_remove = apply(&[
        measure_names_step(FilterUpdateMode::Remove, &["Amount"]),
        measure_names_step(FilterUpdateMode::Add, &[weird, "Spare"]),
    ]);
    assert_eq!(
        after_remove.state[id].predicate(),
        Some(&predicate(&["Spare", "Units", weird]))
    );
    let every = apply(&[measure_names_step(FilterUpdateMode::All, &[])]);
    assert_eq!(every.state[id].predicate(), Some(&FilterPredicate::All));
    let none = apply(&[measure_names_step(FilterUpdateMode::Replace, &[])]);
    assert_eq!(none.state[id].predicate(), Some(&FilterPredicate::Empty));
    let replanned = planned(&workbook, &none.model);
    let nothing = sheet(&replanned, "Top By Measure Value")
        .nothing
        .as_ref()
        .unwrap();
    assert_eq!(
        (nothing.reason, &nothing.origin),
        (NothingReason::NoMeasureTicked, &FilterOrigin::Control)
    );
}

#[test]
fn a_wired_measure_names_step_refuses_unknown_and_ambiguous_labels() {
    let (workbook, mut model, saved) = wired_measure_names();
    let step = measure_names_step(FilterUpdateMode::Add, &["Spare"]);
    let unknown = measure_names_step(FilterUpdateMode::Add, &["Not a measure"]);
    let apply = |model: &SemanticModel, step| {
        apply_inputs_with(model, &workbook, &saved.inputs, "s", &[step], None, None).unwrap_err()
    };
    let error = apply(&model, unknown);
    assert_eq!(error.step, 0);
    assert!(
        error.reason.contains("no measure labelled `Not a measure`"),
        "{error}"
    );
    let rfm_ir::semantic::MeasureDomain::Listed(domain) = &mut model.measure_domains[0].domain
    else {
        panic!("the fixture has no listed domain");
    };
    domain.members[0].label = "Spare".to_owned();
    let error = apply(&model, step);
    assert_eq!(error.step, 0);
    assert_eq!(
        error.reason,
        "the control lists several measures labelled `Spare`"
    );
}

#[test]
fn unticking_every_measure_leaves_a_worksheet_that_shows_nothing_and_sends_no_request() {
    let (workbook, model) = measure_values();
    let saved = planned(&workbook, &model);
    query(&saved, "Top By Measure Value");
    let step = measure_names_step(FilterUpdateMode::Remove, &["Amount", "Units"]);
    let applied = apply_inputs_with(
        &model,
        &workbook,
        &saved.inputs,
        "mn-none",
        std::slice::from_ref(&step),
        None,
        None,
    )
    .unwrap();
    let after = planned(&workbook, &applied.model);
    let sheet = after
        .worksheets
        .iter()
        .find(|w| w.name == "Top By Measure Value")
        .unwrap();
    assert!(
        sheet.query.is_none() && sheet.blockers.is_empty(),
        "{:?}",
        sheet.blockers
    );
    let nothing = sheet.nothing.as_ref().unwrap();
    assert_eq!(nothing.reason, NothingReason::NoMeasureTicked);

    // The deliberate violation keeps the saved measures: the worksheet plans its saved query.
    let kept = plan(
        &applied.model,
        &NameMap::synthetic(&workbook),
        &PlanOptions {
            deviation: Some(Deviation::NothingTickedKeepsLast),
            ..PlanOptions::default()
        },
    )
    .plan;
    let violated = kept
        .worksheets
        .iter()
        .find(|w| w.name == "Top By Measure Value")
        .unwrap();
    assert!(violated.nothing.is_none());
    assert_eq!(
        violated
            .query
            .as_ref()
            .map(|q| rfm_plan::dax::query(q).unwrap()),
        Some(rfm_plan::dax::query(query(&saved, "Top By Measure Value")).unwrap())
    );
}

#[test]
fn a_step_on_measure_names_that_leaves_a_measure_ticked_or_has_no_workbook_is_refused() {
    let (workbook, model) = measure_values();
    let partial = measure_names_step(FilterUpdateMode::Remove, &["Amount"]);
    let error = apply_inputs_with(&model, &workbook, &[], "s", &[partial], None, None)
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("waits for the control's query form"),
        "{error}"
    );
    let unknown = measure_names_step(FilterUpdateMode::Remove, &["Nothing Like It"]);
    let error = apply_inputs_with(&model, &workbook, &[], "s", &[unknown], None, None)
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("no measure labelled `Nothing Like It`"),
        "{error}"
    );
    let all = measure_names_step(FilterUpdateMode::Remove, &["Amount", "Units"]);
    let error = apply(&model, "s", &[all]).unwrap_err().to_string();
    assert!(error.contains("needs the workbook"), "{error}");
}

/// The worksheet `name` of `plan`.
fn sheet<'p>(plan: &'p DataPlan, name: &str) -> &'p rfm_ir::plan::WorksheetPlan {
    plan.worksheets.iter().find(|w| w.name == name).unwrap()
}

#[test]
fn an_emptied_control_records_where_its_state_comes_from() {
    let (workbook, model) = measure_values_shown(true);
    let step = measure_names_step(FilterUpdateMode::Remove, &["Amount", "Units"]);
    let applied = apply_inputs_with(&model, &workbook, &[], "s", &[step], None, None).unwrap();
    let after = planned(&workbook, &applied.model);
    let nothing = sheet(&after, "Top By Measure Value")
        .nothing
        .clone()
        .unwrap();
    assert_eq!(nothing.origin, FilterOrigin::Control);
}

#[test]
fn a_filter_on_measure_names_that_a_parameter_or_an_action_sets_is_not_a_control_emptied() {
    let (workbook, model) = measure_values_shown(true);
    let on_names = |model: &SemanticModel| {
        model
            .filters
            .iter()
            .position(|f| f.id.as_str() == "filter:Top By Measure Value/1")
            .unwrap()
    };
    let driver = rfm_ir::NodeId::parse("parameter:P").unwrap();
    let step = measure_names_step(FilterUpdateMode::Remove, &["Amount", "Units"]);

    // Replay refuses a step on a filter a parameter sets, naming why.
    let mut driven = model.clone();
    let at = on_names(&driven);
    driven.filters[at].drivers.parameters.push(driver.clone());
    let error = apply_inputs_with(
        &driven,
        &workbook,
        &[],
        "s",
        std::slice::from_ref(&step),
        None,
        None,
    )
    .unwrap_err()
    .to_string();
    assert!(error.contains("is set by a parameter"), "{error}");

    // The planner does not read an emptied filter that an action or a parameter sets as
    // showing nothing.
    let applied = apply_inputs_with(&model, &workbook, &[], "s", &[step], None, None).unwrap();
    for drive in [
        |f: &mut rfm_ir::semantic::FilterInfo, id: &rfm_ir::NodeId| {
            f.drivers.parameters.push(id.clone())
        },
        |f: &mut rfm_ir::semantic::FilterInfo, id: &rfm_ir::NodeId| {
            f.drivers.actions.push(id.clone())
        },
    ] {
        let mut model = applied.model.clone();
        let at = on_names(&model);
        drive(&mut model.filters[at], &driver);
        let plan = planned(&workbook, &model);
        let ws = sheet(&plan, "Top By Measure Value");
        assert!(ws.nothing.is_none(), "{:?}", ws.nothing);
    }
}

/// Rule A6: an action on all fields whose sources show different fields (here `Action1_SHOW`
/// from `Source Filtered`, which shows Area, and `Channel Source`, which shows Channel, to
/// `Action Show All`, which saved a filter for each) sets, on a selection on one source, the
/// input of that source's filter and returns the other source's filter to every value, as
/// Tableau holds one selection.
#[test]
fn a_selection_on_one_source_of_an_action_sets_its_filter_and_clears_the_other_sources() {
    let fixture = FIXTURE.replace("\r\n", "\n");
    let from = fixture.find("<worksheet name='Source Filtered'>").unwrap();
    let to = from + fixture[from..].find("</worksheet>").unwrap() + "</worksheet>".len();
    let channel = fixture[from..to]
        .replace("Source Filtered", "Channel Source")
        .replace("Area", "Channel");
    let current = "<filter class='categorical' column='[federated.shop].[Action (Area)]'>
            <groupfilter function='level-members' level='[Area]' user:ui-action-filter='[Action1_SHOW]' user:ui-enumeration='all' user:ui-marker='enumerate' />
          </filter>";
    let other = "
          <filter class='categorical' column='[federated.shop].[Action (Channel)]'>
            <groupfilter function='level-members' level='[Channel]' user:ui-action-filter='[Action1_SHOW]' user:ui-enumeration='all' user:ui-marker='enumerate' />
          </filter>";
    let window = "<window class='worksheet' hidden='true' name='Source Filtered' />";
    let zone = "<zone h='3125' id='2' name='Source Filtered' w='100000' x='0' y='0' />";
    let mut xml = fixture.clone();
    xml.insert_str(to, &format!("\n    {channel}"));
    let xml = xml
        .replacen(current, &format!("{current}{other}"), 1)
        .replacen(
            window,
            &format!(
                "{window}\n    {}",
                window.replace("Source Filtered", "Channel Source")
            ),
            1,
        )
        .replacen(
            zone,
            &format!(
                "{zone}\n          {}",
                zone.replace("Source Filtered", "Channel Source")
                    .replace("id='2'", "id='96'")
            ),
            1,
        );
    let (workbook, mut model) = load_xml(&xml);
    let id_of = |name: &str| {
        model
            .worksheets
            .iter()
            .find(|w| w.name == name)
            .unwrap()
            .id
            .clone()
    };
    let (target, sources) = (
        id_of("Action Show All"),
        vec![id_of("Source Filtered"), id_of("Channel Source")],
    );
    model.actions.retain(|a| a.name.contains("SHOW"));
    for action in &mut model.actions {
        action.sources = sources.clone();
        action.targets = vec![target.clone()];
    }
    let saved = planned(&workbook, &model);
    assert!(
        saved.unserved_actions.is_empty(),
        "{:?}",
        saved.unserved_actions
    );
    let module = saved
        .worksheets
        .iter()
        .find(|w| w.name == "Action Show All")
        .and_then(|w| w.module.clone())
        .unwrap();
    let mut ids: Vec<String> = module
        .inputs
        .iter()
        .map(|u| u.input.clone())
        .filter(|i| i.starts_with("action:filter:Action Show All/"))
        .collect();
    ids.sort();
    assert_eq!(ids.len(), 2, "{:?}", module.inputs);
    // Which input is which source's, from the plan's record of the action.
    let write_of = |source: &rfm_ir::NodeId| {
        saved
            .actions
            .iter()
            .flat_map(|a| &a.writes)
            .find(|w| w.sources.contains(source))
            .unwrap()
            .input
            .clone()
    };
    let (area, chan) = (write_of(&sources[0]), write_of(&sources[1]));
    assert_ne!(area, chan);
    let members = |v: &[&str]| {
        InputValue::Filter(FilterPredicate::In {
            ranges: Vec::new(),
            values: v.iter().map(|v| text(v)).collect(),
        })
    };
    let all = InputValue::Filter(FilterPredicate::All);
    let channels = |rows: &[&str]| -> rfm_ir::oracle::EffectiveState {
        let table = serde_json::json!({
            "columns": [
                { "fieldName": "Channel", "fieldId": "[federated.shop].[none:Channel:nk]", "dataType": "string" },
                { "fieldName": "SUM(Amount)", "fieldId": "[federated.shop].[sum:Amount:qk]", "dataType": "float" },
            ],
            "rows": rows.iter().map(|c| serde_json::json!([
                { "value": c, "formatted": c }, { "value": 1.5, "formatted": "1.5" },
            ])).collect::<Vec<_>>(),
        });
        serde_json::from_value(serde_json::json!({
            "activeSheet": "Board",
            "parameters": [],
            "selections": [{ "worksheet": "Channel Source", "tables": [table] }],
        }))
        .unwrap()
    };
    let run = |steps: &[Step],
               state: &rfm_ir::oracle::EffectiveState,
               deviation: Option<rfm_plan::Deviation>| {
        apply_inputs(&model, &saved.inputs, "s", steps, Some(state), deviation).unwrap()
    };

    // A selection on the first source sets its filter; the other source's shows every value.
    let first = run(&[select_step()], &areas(&[Some("North")]), None);
    assert!(first.rewritten.is_empty(), "{:?}", first.rewritten);
    assert_eq!(first.state.get(&area), Some(&members(&["North"])));
    assert_eq!(first.state.get(&chan), Some(&all));

    // A selection on the second source: the first source's filter shows every value.
    let on_channel = Step::SelectMarks {
        worksheet: "Channel Source".into(),
        field: "Channel".into(),
        values: vec![NativeValue::String("Web".into())],
        mode: rfm_ir::oracle::SelectionMode::Replace,
    };
    let second = run(&[on_channel], &channels(&["Web"]), None);
    assert_eq!(second.state.get(&chan), Some(&members(&["Web"])));
    assert_eq!(second.state.get(&area), Some(&all));

    // The teeth: the other source's filter set to no value excludes every row instead.
    let deviated = run(
        &[select_step()],
        &areas(&[Some("North")]),
        Some(rfm_plan::Deviation::ActionOtherSourcesEmpty),
    );
    assert_eq!(deviated.state.get(&area), Some(&members(&["North"])));
    assert_eq!(
        deviated.state.get(&chan),
        Some(&InputValue::Filter(FilterPredicate::Empty))
    );
}

/// A data source `rel` with a date column `D`, and one worksheet per relative-date filter:
/// counted from today and keeping nulls, and anchored at a date of its own.
fn relative_dates() -> (Workbook, SemanticModel) {
    let sheet = |name: &str, filter: &str| {
        format!(
            "<worksheet name='{name}'><table><view><datasources><datasource caption='rel' name='federated.rel' /></datasources>\
             <datasource-dependencies datasource='federated.rel'>\
             <column datatype='integer' name='[Id]' role='dimension' type='ordinal' />\
             <column datatype='date' name='[D]' role='dimension' type='ordinal' />\
             <column-instance column='[Id]' derivation='None' name='[none:Id:ok]' pivot='key' type='ordinal' />\
             <column-instance column='[D]' derivation='None' name='[none:D:qk]' pivot='key' type='quantitative' />\
             </datasource-dependencies>\
             <filter class='relative-date' column='[federated.rel].[none:D:qk]' {filter} />\
             <slices><column>[federated.rel].[none:D:qk]</column></slices>\
             <aggregation value='true' /></view><style />\
             <panes><pane><view><breakdown value='auto' /></view><mark class='Text' /></pane></panes>\
             <rows>[federated.rel].[none:Id:ok]</rows><cols /></table></worksheet>"
        )
    };
    let records: String = [("Id", "integer"), ("D", "date")]
        .iter()
        .map(|(c, t)| {
            format!(
                "<metadata-record class='column'><remote-name>{c}</remote-name><local-name>[{c}]</local-name>\
                 <parent-name>[Extract]</parent-name><local-type>{t}</local-type></metadata-record>"
            )
        })
        .collect();
    let xml = format!(
        "<?xml version='1.0' encoding='utf-8' ?>\n\
         <workbook original-version='18.1' source-build='0.0.0 (synthetic)' source-platform='win' version='18.1'>\
         <datasources><datasource caption='rel' inline='true' name='federated.rel' version='18.1'>\
         <connection class='federated'><relation connection='db.rel' name='rel' table='[dbo].[rel]' type='table' /></connection>\
         <column datatype='integer' name='[Id]' role='dimension' type='ordinal' />\
         <column datatype='date' name='[D]' role='dimension' type='ordinal' />\
         <extract count='-1' enabled='true' units='records'>\
         <connection class='hyper' dbname='Data/Extracts/rel.hyper' schema='Extract' tablename='Extract'>\
         <relation name='Extract' table='[Extract].[Extract]' type='table' /><metadata-records>{records}</metadata-records>\
         </connection></extract></datasource></datasources>\
         <worksheets>{}{}</worksheets>\
         <windows source-height='30'><window class='worksheet' name='Today' /><window class='worksheet' name='Anchored' /></windows>\
         </workbook>\n",
        sheet(
            "Today",
            "first-period='0' include-future='true' include-null='true' last-period='0' period-type='year'"
        ),
        sheet(
            "Anchored",
            "anchor='#2024-03-15#' first-period='-1' include-future='true' include-null='false' last-period='0' period-type='month'"
        ),
    );
    load_xml(&xml)
}

fn relative_step(
    worksheet: &str,
    period: DatePeriod,
    range: DateRange,
    range_n: Option<i32>,
    anchor: Option<NativeValue>,
) -> Step {
    Step::ApplyRelativeDateFilter {
        worksheet: worksheet.into(),
        field: "D".into(),
        period,
        range,
        range_n,
        anchor_date: anchor,
    }
}

fn day(date: &str) -> NativeValue {
    NativeValue::Date { date: date.into() }
}

fn date_range(min: &str, max: &str, keep_null: bool) -> FilterPredicate {
    let date = |value: &str| Literal::Date {
        value: value.to_owned(),
    };
    FilterPredicate::Range {
        min: Some(date(min)),
        max: Some(date(max)),
        keep_null,
    }
}

/// Each range Tableau's relative-date control offers, as the window the planner reads: the
/// periods counted from the step's anchor, the period up to the anchor for "to date", nulls
/// kept as the saved filter keeps them, and the filter recorded as the scenario's.
#[test]
fn a_relative_date_step_sets_the_window_counted_from_its_anchor() {
    let (workbook, model) = relative_dates();
    let window = |step: Step| {
        let plan = planned(&workbook, &apply(&model, "s", &[step]).unwrap());
        let f = &query(&plan, "Today").filters;
        assert_eq!(f.len(), 1, "{f:?}");
        assert_eq!(f[0].origin, FilterOrigin::Scenario);
        f[0].predicate.clone()
    };
    let at = |d: &str| Some(day(d));
    let cases = [
        // The two scenarios of the capture.
        (
            relative_step(
                "Today",
                DatePeriod::Years,
                DateRange::Current,
                None,
                at("2020-06-30"),
            ),
            date_range("2020-01-01", "2020-12-31", true),
        ),
        (
            relative_step(
                "Today",
                DatePeriod::Years,
                DateRange::LastN,
                Some(2),
                at("2020-12-30"),
            ),
            date_range("2019-01-01", "2020-12-31", true),
        ),
        (
            relative_step(
                "Today",
                DatePeriod::Years,
                DateRange::ToDate,
                None,
                at("2020-06-30"),
            ),
            date_range("2020-01-01", "2020-06-30", true),
        ),
        (
            relative_step(
                "Today",
                DatePeriod::Months,
                DateRange::Last,
                None,
                Some(NativeValue::DateTime {
                    date_time: "2020-06-30T00:00:00".into(),
                }),
            ),
            date_range("2020-05-01", "2020-05-31", true),
        ),
        (
            relative_step(
                "Today",
                DatePeriod::Quarters,
                DateRange::Next,
                None,
                at("2020-06-30"),
            ),
            date_range("2020-07-01", "2020-09-30", true),
        ),
        (
            relative_step(
                "Today",
                DatePeriod::Days,
                DateRange::NextN,
                Some(3),
                at("2020-06-30"),
            ),
            date_range("2020-06-30", "2020-07-02", true),
        ),
        (
            relative_step(
                "Today",
                DatePeriod::Weeks,
                DateRange::LastN,
                Some(1),
                at("2020-07-01"),
            ),
            date_range("2020-06-28", "2020-07-04", true),
        ),
    ];
    for (step, expected) in cases {
        assert_eq!(window(step.clone()), expected, "{step:?}");
    }
    // An anchored filter takes the step's anchor.
    let plan = planned(
        &workbook,
        &apply(
            &model,
            "s",
            &[relative_step(
                "Anchored",
                DatePeriod::Months,
                DateRange::Current,
                None,
                at("2020-06-30"),
            )],
        )
        .unwrap(),
    );
    assert_eq!(
        query(&plan, "Anchored").filters[0].predicate,
        date_range("2020-06-01", "2020-06-30", false)
    );
}

/// Under the deliberate violation the step leaves the filter as the workbook saved it.
#[test]
fn a_relative_date_step_ignored_leaves_the_saved_filter() {
    let (workbook, model) = relative_dates();
    let step = relative_step(
        "Anchored",
        DatePeriod::Years,
        DateRange::Current,
        None,
        Some(day("2020-06-30")),
    );
    let ignored = rfm_pipeline::scenario::apply_captured(
        &model,
        "s",
        &[step],
        None,
        Some(Deviation::RelativeDateStepIgnored),
    )
    .unwrap();
    assert_eq!(
        query(&planned(&workbook, &ignored), "Anchored").filters,
        query(&planned(&workbook, &model), "Anchored").filters
    );
}

#[test]
fn relative_date_steps_the_filter_cannot_take_are_refused() {
    let (_, model) = relative_dates();
    let refused = |step: Step| apply(&model, "s", &[step]).unwrap_err().reason;
    let at = Some(day("2020-06-30"));
    assert!(
        refused(relative_step(
            "Today",
            DatePeriod::Hours,
            DateRange::Current,
            None,
            at.clone()
        ))
        .contains("hours")
    );
    for range in [DateRange::LastN, DateRange::NextN] {
        for n in [None, Some(0)] {
            assert!(
                refused(relative_step(
                    "Today",
                    DatePeriod::Years,
                    range,
                    n,
                    at.clone()
                ))
                .contains("at least one period"),
                "{range:?} {n:?}"
            );
        }
    }
    // The named refusal: a filter anchored at a date of its own, under a step without one.
    assert!(
        refused(relative_step(
            "Anchored",
            DatePeriod::Years,
            DateRange::Current,
            None,
            None
        ))
        .contains("gives no anchor")
    );
    assert!(
        refused(relative_step(
            "Today",
            DatePeriod::Years,
            DateRange::Current,
            None,
            Some(NativeValue::DateTime {
                date_time: "2020-06-30T07:00:00".into()
            })
        ))
        .contains("time of day")
    );
    let mut other = relative_step("Today", DatePeriod::Years, DateRange::Current, None, at);
    if let Step::ApplyRelativeDateFilter { field, .. } = &mut other {
        *field = "Id".into();
    }
    assert!(refused(other).contains("no filter"));
    // A filter of another kind.
    let (_, variants) = load();
    let step = Step::ApplyRelativeDateFilter {
        worksheet: "Range Row".into(),
        field: "Amount".into(),
        period: DatePeriod::Years,
        range: DateRange::Current,
        range_n: None,
        anchor_date: Some(day("2020-06-30")),
    };
    assert!(
        apply(&variants, "s", &[step])
            .unwrap_err()
            .reason
            .contains("not a relative date")
    );
}

/// A step without an anchor on a filter counted from today keeps it counted from today.
#[test]
fn a_relative_date_step_without_an_anchor_counts_from_today() {
    let (_, model) = relative_dates();
    let after = apply(
        &model,
        "s",
        &[relative_step(
            "Today",
            DatePeriod::Months,
            DateRange::LastN,
            Some(3),
            None,
        )],
    )
    .unwrap();
    let ws = after.worksheets.iter().find(|w| w.name == "Today").unwrap();
    let kinds: Vec<&FilterKind> = after
        .filters
        .iter()
        .filter(|f| ws.filters.contains(&f.id))
        .map(|f| &f.kind)
        .collect();
    assert_eq!(
        kinds,
        [&FilterKind::RelativeDate {
            period: Some("month".into()),
            first: Some(-2),
            last: Some(0),
            anchor: None,
            include_future: Some(true),
            include_null: Some(true),
        }]
    );
}
