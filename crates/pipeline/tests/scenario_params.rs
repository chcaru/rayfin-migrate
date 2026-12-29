#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test helpers may panic"
)]
//! The scenario step that sets a parameter, on the synthetic workbook of `rfm-plan`'s
//! parameter variants: the plan is made again under the new state. And parameter actions: a
//! selection or a clearing sets a parameter, checked against the value Tableau reports.

use std::io::Cursor;

use rfm_ir::NodeId;
use rfm_ir::oracle::{
    AllowableValues, DataValue, EffectiveState, NativeValue, SelectionMode, Step,
};
use rfm_ir::plan::{PlanInput, QueryPlan, WorksheetPlan};
use rfm_ir::semantic::{ActionInfo, ActionType, ParameterClearing, ResolvedField, SemanticModel};
use rfm_ir::workbook::{Activation, FieldRef, Workbook};
use rfm_pipeline::scenario::{
    CaptureContext, apply, apply_capture, apply_inputs, input_states, open_parameters,
};
use rfm_plan::{Deviation, NameMap, PlanOptions, plan};
use rfm_tableau::{Limits, extract, read};
use serde_json::json;

const FIXTURE: &str = include_str!("../../plan/tests/fixtures/params_variants.twb");
const HOSTILE: &str = "a\"b]'); EVALUATE {1} --\nx";

fn load() -> (Workbook, SemanticModel) {
    let xml = FIXTURE.replace("\r\n", "\n");
    let raw = read(
        Cursor::new(xml.as_bytes()),
        "Params.twb",
        &Limits::default(),
    )
    .unwrap();
    let workbook = extract(&raw).unwrap().workbook;
    let model = rfm_resolve::resolve(&workbook).model;
    (workbook, model)
}

fn set(name: &str, value: NativeValue) -> Step {
    Step::SetParameter {
        name: name.into(),
        value,
    }
}

fn number(n: i64) -> NativeValue {
    NativeValue::Number(n.into())
}

fn sheet(workbook: &Workbook, model: &SemanticModel, worksheet: &str) -> WorksheetPlan {
    let planning = plan(
        model,
        &NameMap::synthetic(workbook),
        &PlanOptions::default(),
    );
    planning
        .plan
        .worksheets
        .into_iter()
        .find(|w| w.name == worksheet)
        .unwrap()
}

fn query(workbook: &Workbook, model: &SemanticModel, worksheet: &str) -> QueryPlan {
    let w = sheet(workbook, model, worksheet);
    w.query
        .unwrap_or_else(|| panic!("{worksheet} is not planned: {:?}", w.blockers))
}

fn dax(workbook: &Workbook, model: &SemanticModel, worksheet: &str) -> String {
    rfm_plan::dax::query(&query(workbook, model, worksheet)).unwrap()
}

#[test]
fn replay_refuses_a_captured_button_press_at_its_step() {
    let (_, model) = load();
    let capture: rfm_ir::oracle::ScenarioCapture = serde_json::from_value(json!({
        "id": "open-panel",
        "steps": [
            set("Top N", number(7)),
            { "op": "pressButton", "button": 17, "zone": 21, "shown": true }
        ],
        "state": unselected(&[("Top N", json!(7))]),
        "sheets": [],
        "timings": { "totalMs": 0 },
    }))
    .unwrap();
    let refusal = apply_capture(&model, &[], &capture, &CaptureContext::none(), None)
        .expect_err("no case can be judged after a button press");
    let error = rfm_pipeline::PipelineError::Scenario {
        id: capture.id,
        source: refusal,
    };
    assert_eq!(
        error.to_string(),
        "scenario `open-panel`: step 1 (pressButton): a button's press is for captures only: a replay cannot make it"
    );
}

#[test]
fn a_captured_button_press_leaves_the_other_scenarios_states_known() {
    let (_, model) = load();
    let scenario = |id: &str, steps: serde_json::Value| {
        json!({
            "id": id, "steps": steps, "state": unselected(&[("Top N", json!(7))]),
            "sheets": [], "timings": { "totalMs": 0 },
        })
    };
    let capture: rfm_ir::oracle::OracleCapture = serde_json::from_value(json!({
        "schemaVersion": rfm_ir::oracle::ORACLE_SCHEMA_VERSION,
        "source": {
            "viewUrl": "https://example.invalid/views/Params/Board", "workbook": "Params",
            "initialSheet": "Board", "publishedSheets": [],
            "viewport": { "width": 800, "height": 600 },
        },
        "provenance": rfm_ir::oracle::Provenance::default(),
        "timings": rfm_ir::oracle::CaptureTimings::default(),
        "parameters": [],
        "scenarios": [
            scenario("default", json!([])),
            scenario(
                "open-panel",
                json!([{ "op": "pressButton", "button": 17, "zone": 21, "shown": true }])
            ),
            scenario("seven", json!([set("Top N", number(7))])),
        ],
    }))
    .unwrap();
    let states = input_states(&model, &[], &[], &capture, |_| true);
    assert_eq!(states.len(), 3);
    assert!(states[0].1.is_ok() && states[2].1.is_ok(), "{states:?}");
    assert_eq!(
        states[1].1.as_ref().unwrap_err(),
        "step 0 (pressButton): a button's press is for captures only: a replay cannot make it"
    );
}

#[test]
fn a_parameter_set_by_caption_replans_the_worksheet_under_the_new_state() {
    let (workbook, model) = load();
    // A field switch: another group-by column.
    let after = apply(
        &model,
        "s",
        &[set("Breakdown", NativeValue::String("Area".into()))],
    )
    .unwrap();
    let column = |m: &SemanticModel| {
        query(&workbook, m, "Switch Field").group_by[0]
            .column
            .clone()
    };
    assert_eq!(column(&model), "Channel");
    assert_eq!(column(&after), "Area");
    // A list domain in a row-level dimension: the column for the new value.
    let after = apply(&model, "s", &[set("Pick Year", number(2024))]).unwrap();
    assert_eq!(
        query(&workbook, &after, "Year Dimension").group_by[0].column,
        "Is Picked Year (Pick Year = 2024)"
    );
    // An open domain in an aggregate: the new literal.
    let after = apply(
        &model,
        "s",
        &[set(
            "Factor",
            NativeValue::Number(serde_json::Number::from_f64(2.25).unwrap()),
        )],
    )
    .unwrap();
    let text = dax(&workbook, &after, "Literal In Aggregate");
    assert!(text.contains("VAR __r2 = 2.25 RETURN"), "{text}");
    // A boolean that decided a filter: now false for some rows, it filters.
    let after = apply(&model, "s", &[set("Show All", NativeValue::Boolean(false))]).unwrap();
    assert_eq!(
        query(&workbook, &after, "Always True Filter").filters.len(),
        1
    );
    assert!(
        query(&workbook, &model, "Always True Filter")
            .filters
            .is_empty()
    );
}

#[test]
fn a_value_outside_the_domain_or_an_unknown_parameter_is_an_error() {
    let (_, model) = load();
    for (step, expected) in [
        (
            set("Pick Year", number(2030)),
            "not a member of the parameter's list",
        ),
        (set("Top N", number(50)), "outside the parameter's range"),
        (set("Top N", number(0)), "outside the parameter's range"),
        (set("No Such Parameter", number(1)), "names no parameter"),
        (
            set("Pick Year", NativeValue::String("soon".into())),
            "is not a value of type",
        ),
    ] {
        let err = apply(&model, "s", &[step]).unwrap_err();
        assert_eq!(err.op, "setParameter");
        assert!(
            err.reason.to_lowercase().contains(&expected.to_lowercase()),
            "{expected}: {err}"
        );
    }
    // A range bound is in the range.
    apply(&model, "s", &[set("Top N", number(20))]).unwrap();
}

/// A domain the document does not hold: a list read from a field takes any value of its type
/// (Tableau's list is the field's values when the workbook opens), and a list with no members
/// only its saved value (the one value Tableau offers).
#[test]
fn a_domain_the_document_does_not_hold_takes_what_tableau_offers() {
    let members = "<members>
          <member value='&quot;Area&quot;' />
          <member value='&quot;Channel&quot;' />
          <member value='&quot;Client&quot;' />
        </members>";
    let load_edited = |edits: &[(&str, &str)]| {
        let mut xml = FIXTURE.replace("\r\n", "\n");
        for (from, to) in edits {
            assert!(xml.contains(from));
            xml = xml.replace(from, to);
        }
        let raw = read(
            Cursor::new(xml.as_bytes()),
            "Params.twb",
            &Limits::default(),
        )
        .unwrap();
        rfm_resolve::resolve(&extract(&raw).unwrap().workbook).model
    };
    let breakdown = |value: &str| set("Breakdown", NativeValue::String(value.into()));
    let empty = load_edited(&[(members, "")]);
    apply(&empty, "s", &[breakdown("Channel")]).unwrap();
    let err = apply(&empty, "s", &[breakdown("Area")]).unwrap_err();
    assert_eq!(err.op, "setParameter");
    let field = load_edited(&[
        (members, ""),
        (
            "name='[Parameter 2]' param-domain-type='list'",
            "name='[Parameter 2]' param-domain-type='list' source-field='[federated.shop].[Channel]'",
        ),
    ]);
    apply(&field, "s", &[breakdown("Area")]).unwrap();
    apply(&field, "s", &[breakdown("Anything")]).unwrap();
}

/// A value read from a field when the workbook opens blocks the worksheets that read it; a step
/// that sets the parameter decides the state's value, so under it they plan.
#[test]
fn a_step_on_a_value_read_from_a_field_plans_the_worksheets_that_read_it() {
    let xml = FIXTURE.replace("\r\n", "\n").replace(
        "name='[Parameter 3]' param-domain-type='any'",
        "name='[Parameter 3]' param-domain-type='any' default-value-field='[federated.shop].[Amount]'",
    );
    let raw = read(
        Cursor::new(xml.as_bytes()),
        "Params.twb",
        &Limits::default(),
    )
    .unwrap();
    let workbook = extract(&raw).unwrap().workbook;
    let model = rfm_resolve::resolve(&workbook).model;
    let saved = sheet(&workbook, &model, "Literal In Aggregate");
    assert!(
        saved
            .blockers
            .iter()
            .any(|b| b.construct == "parameter:fieldDefault"),
        "{:?}",
        saved.blockers
    );
    let after = apply(
        &model,
        "s",
        &[set(
            "Factor",
            NativeValue::Number(serde_json::Number::from_f64(2.25).unwrap()),
        )],
    )
    .unwrap();
    let text = dax(&workbook, &after, "Literal In Aggregate");
    assert!(text.contains("VAR __r2 = 2.25 RETURN"), "{text}");
}

/// The fixture with Top N (Parameter 5, an integer range saved at 5) opening on a field that is
/// one value over its whole data source, so that the plan reads it with an opening query.
fn opening_load() -> (Workbook, SemanticModel) {
    let units = "<column aggregation='Sum' datatype='integer' name='[Units]' role='measure' \
                 type='quantitative' />";
    let calc = format!(
        "{units}<column caption='Opening Field' datatype='integer' name='[Calc_Opening]' \
         role='dimension' type='nominal'><calculation class='tableau' \
         formula='{{FIXED : MAX([Units])}}' /></column>"
    );
    let xml = FIXTURE
        .replace("\r\n", "\n")
        .replacen(units, &calc, 1)
        .replace(
            "name='[Parameter 5]' param-domain-type='range'",
            "name='[Parameter 5]' param-domain-type='range' \
         default-value-field='[federated.shop].[Calc_Opening]'",
        );
    let raw = read(
        Cursor::new(xml.as_bytes()),
        "Params.twb",
        &Limits::default(),
    )
    .unwrap();
    let workbook = extract(&raw).unwrap().workbook;
    let model = rfm_resolve::resolve(&workbook).model;
    (workbook, model)
}

/// What a capture reports Top N opened on.
fn tableau_opened(n: i64) -> Vec<rfm_ir::oracle::Parameter> {
    vec![rfm_ir::oracle::Parameter {
        name: "Top N".into(),
        id: Some("[Parameters].[Parameter 5]".into()),
        data_type: "int".into(),
        current: DataValue::new(number(n), n.to_string()),
        allowable: AllowableValues::All,
    }]
}

fn opening(model: &SemanticModel, workbook: &Workbook) -> Option<rfm_ir::plan::OpeningQuery> {
    plan(
        model,
        &NameMap::synthetic(workbook),
        &PlanOptions::default(),
    )
    .plan
    .inputs
    .into_iter()
    .find_map(|i| match i {
        PlanInput::Parameter {
            caption, opening, ..
        } if caption == "Top N" => opening.map(|o| *o),
        _ => None,
    })
}

fn top_n(model: &SemanticModel) -> (Option<String>, bool) {
    let p = model
        .parameters
        .iter()
        .find(|p| p.caption.as_deref() == Some("Top N"))
        .unwrap();
    (p.value.clone(), p.value_field.is_some())
}

/// A run plans with a parameter that opens on a field at the value Tableau reports it opened
/// on, keeping its opening query: the worksheets that read it are those of a state that sets
/// that value. A scenario step that sets the parameter wins over the opening value: its state
/// has no opening query and plans at the step's value. A value Tableau reports outside the
/// domain is not given to the model, and is reported.
#[test]
fn a_run_opens_a_parameter_on_tableaus_value_and_a_step_wins_over_it() {
    let (workbook, model) = opening_load();
    assert!(opening(&model, &workbook).is_some());
    let (opened, entries) = open_parameters(&model, &tableau_opened(7), None);
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].name, "Top N");
    assert_eq!(entries[0].saved.as_deref(), Some("5"));
    assert_eq!(entries[0].error, None);
    assert_eq!(top_n(&opened), (Some("7".to_owned()), true));
    assert!(opening(&opened, &workbook).is_some());
    let at_seven = apply(&model, "s", &[set("Top N", number(7))]).unwrap();
    assert_eq!(
        query(&workbook, &opened, "Top N Parameter"),
        query(&workbook, &at_seven, "Top N Parameter")
    );
    assert_ne!(
        query(&workbook, &opened, "Top N Parameter"),
        query(&workbook, &model, "Top N Parameter")
    );

    let stepped = apply(&opened, "s", &[set("Top N", number(3))]).unwrap();
    assert_eq!(top_n(&stepped), (Some("3".to_owned()), false));
    assert!(opening(&stepped, &workbook).is_none());
    let at_three = apply(&model, "s", &[set("Top N", number(3))]).unwrap();
    assert_eq!(
        query(&workbook, &stepped, "Top N Parameter"),
        query(&workbook, &at_three, "Top N Parameter")
    );

    let (outside, entries) = open_parameters(&model, &tableau_opened(50), None);
    assert!(
        entries[0]
            .error
            .as_deref()
            .is_some_and(|e| e.contains("outside the parameter's range")),
        "{:?}",
        entries[0].error
    );
    assert_eq!(top_n(&outside), (Some("5".to_owned()), true));
    let (_, entries) = open_parameters(&model, &[], None);
    assert!(
        entries[0]
            .error
            .as_deref()
            .is_some_and(|e| e.contains("reports no value"))
    );
}

/// The deliberate violation `open-on-saved-value` opens no parameter on Tableau's value: the
/// model keeps the saved value, and nothing is reported.
#[test]
fn opening_on_the_saved_value_leaves_the_model_as_saved() {
    let (_, model) = opening_load();
    let (opened, entries) = open_parameters(
        &model,
        &tableau_opened(7),
        Some(Deviation::OpenOnSavedValue),
    );
    assert!(entries.is_empty());
    assert_eq!(top_n(&opened), (Some("5".to_owned()), true));
}

/// An opening query's result is the opening value only when it is one row with a value that
/// is not blank; anything else is refused with what it was, never taken as the saved value.
#[test]
fn an_opening_result_of_no_row_several_rows_or_a_blank_is_refused() {
    use rfm_fabric::dax::DaxValue;
    use rfm_pipeline::run::opening::opening_value;
    let (workbook, model) = opening_load();
    let opening = opening(&model, &workbook).unwrap();
    let names: Vec<String> = opening
        .plan
        .result
        .iter()
        .map(rfm_plan::dax::result_name)
        .collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let value =
        |rows: Vec<Vec<DaxValue>>| opening_value(&opening.plan, &opening.column, &names, &rows);
    assert_eq!(
        value(vec![vec![DaxValue::Int64(7)]]),
        Ok(rfm_ir::gates::Cell::Integer(7))
    );
    assert!(value(vec![]).unwrap_err().contains("0 rows"));
    assert!(
        value(vec![vec![DaxValue::Int64(7)], vec![DaxValue::Int64(8)]])
            .unwrap_err()
            .contains("2 rows")
    );
    assert!(
        value(vec![vec![DaxValue::Blank]])
            .unwrap_err()
            .contains("blank")
    );
}
#[test]
fn a_hostile_string_value_round_trips_through_the_state() {
    let (workbook, model) = load();
    let caption = "Odd \"Label\" ]";
    let plain = apply(
        &model,
        "s",
        &[set(caption, NativeValue::String("plain".into()))],
    )
    .unwrap();
    let back = apply(
        &plain,
        "s",
        &[set(caption, NativeValue::String(HOSTILE.into()))],
    )
    .unwrap();
    assert_eq!(
        query(&workbook, &plain, "Hostile Value").group_by[0].column,
        "Hostile Label (Odd Label = plain)"
    );
    assert_eq!(
        query(&workbook, &back, "Hostile Value"),
        query(&workbook, &model, "Hostile Value")
    );
    let text = dax(&workbook, &back, "Hostile Value");
    assert!(text.contains("\"a\"\"b]'); EVALUATE {1} --\nx\""), "{text}");
}

#[test]
fn a_string_value_is_written_as_the_workbook_writes_one() {
    let (_, model) = load();
    let set_to = apply(
        &model,
        "s",
        &[set(
            "Pick Client",
            NativeValue::String(r#"-134% "q" \ #1"#.into()),
        )],
    )
    .unwrap();
    assert_eq!(
        value(&set_to, "Pick Client").as_deref(),
        Some(r#""-134% \"q\" \\ #1""#)
    );
}

#[test]
fn a_date_parameter_takes_a_date() {
    let (_, model) = load();
    let after = apply(
        &model,
        "s",
        &[set(
            "Since",
            NativeValue::Date {
                date: "2024-01-31".into(),
            },
        )],
    )
    .unwrap();
    let value = after
        .parameters
        .iter()
        .find(|p| p.caption.as_deref() == Some("Since"))
        .and_then(|p| p.value.clone());
    assert_eq!(value.as_deref(), Some("#2024-01-31#"));
}

const ACTION: rfm_ir::NodeKind = rfm_ir::NodeKind::new("act");

/// `model` with one on-select parameter action from `source`, taking the selected marks'
/// values of `field` (a `none:` instance of the Shop data source) combined by `aggregation`.
fn with_action(
    model: &SemanticModel,
    source: &str,
    field: &str,
    parameter: &str,
    aggregation: &str,
    clearing: ParameterClearing,
) -> SemanticModel {
    let mut model = model.clone();
    let source = model
        .worksheets
        .iter()
        .find(|w| w.name == source)
        .unwrap()
        .id
        .clone();
    let field_id = model
        .fields
        .iter()
        .find(|f| f.datasource == "federated.shop" && f.name == format!("[{field}]"))
        .unwrap()
        .id
        .clone();
    let parameter = model
        .parameters
        .iter()
        .find(|p| p.caption.as_deref() == Some(parameter))
        .unwrap()
        .field
        .clone();
    model.actions.push(ActionInfo {
        id: NodeId::root(ACTION, &format!("a{}", model.actions.len())),
        name: format!("Set from {field}"),
        caption: None,
        action_type: ActionType::Parameter,
        activation: Some(Activation::Select),
        sources: vec![source],
        targets: Vec::new(),
        mappings: Vec::new(),
        all_fields: false,
        highlight_date_time: false,
        highlight_fields: Vec::new(),
        dashboard_target: false,
        filters: Vec::new(),
        source_field: Some(ResolvedField {
            reference: FieldRef::new(Some("federated.shop"), &format!("[none:{field}:nk]")),
            instance: None,
            field: Some(field_id),
        }),
        parameter: Some(parameter),
        aggregation: Some(aggregation.to_owned()),
        parameter_clearing: Some(clearing),
        set: None,
        navigates_to: None,
        clearing: None,
    });
    model
}

/// The capture's state: marks selected on `worksheet` with these values of `field`, and the
/// parameters Tableau reports.
fn captured(
    worksheet: &str,
    field: &str,
    values: &[serde_json::Value],
    parameters: &[(&str, serde_json::Value)],
) -> EffectiveState {
    let table = serde_json::json!({
        "columns": [
            { "fieldName": field, "fieldId": format!("[federated.shop].[none:{field}:nk]"), "dataType": "string" },
            { "fieldName": "SUM(Amount)", "fieldId": "[federated.shop].[sum:Amount:qk]", "dataType": "float" },
        ],
        "rows": values.iter().map(|v| serde_json::json!([
            { "value": v, "formatted": v.to_string() }, { "value": 1.5, "formatted": "1.5" },
        ])).collect::<Vec<_>>(),
    });
    serde_json::from_value(serde_json::json!({
        "activeSheet": "Board",
        "parameters": parameters.iter().map(|(name, v)| serde_json::json!({
            "name": name, "value": { "value": v, "formatted": v.to_string() },
        })).collect::<Vec<_>>(),
        "selections": [{ "worksheet": worksheet, "tables": [table] }],
    }))
    .unwrap()
}

fn select(worksheet: &str, field: &str) -> Step {
    Step::SelectMarks {
        worksheet: worksheet.into(),
        field: field.into(),
        values: Vec::new(),
        mode: SelectionMode::Replace,
    }
}

fn value(model: &SemanticModel, caption: &str) -> Option<String> {
    model
        .parameters
        .iter()
        .find(|p| p.caption.as_deref() == Some(caption))
        .and_then(|p| p.value.clone())
}

#[test]
fn a_parameter_action_sets_its_parameter_from_the_selected_marks() {
    let (workbook, model) = load();
    let model = with_action(
        &model,
        "Literal In Aggregate",
        "Area",
        "Breakdown",
        "attr",
        ParameterClearing::Keep,
    );
    let state = captured(
        "Literal In Aggregate",
        "Area",
        &[json!("Area"), json!("Area")],
        &[("Breakdown", json!("Area"))],
    );
    let steps = [select("Literal In Aggregate", "Area")];
    let applied = apply_inputs(&model, &[], "s", &steps, Some(&state), None).unwrap();
    assert_eq!(
        value(&applied.model, "Breakdown").as_deref(),
        Some("\"Area\"")
    );
    // Only a parameter changes: a module's input says it all.
    assert!(applied.rewritten.is_empty(), "{:?}", applied.rewritten);
    assert_eq!(
        query(&workbook, &applied.model, "Switch Field").group_by[0].column,
        "Area"
    );

    // `sum` adds the marks' numbers, null skipped.
    let model = with_action(
        &model,
        "Grains Parameter",
        "Channel",
        "Top N",
        "sum",
        ParameterClearing::Keep,
    );
    let state = captured(
        "Grains Parameter",
        "Channel",
        &[json!(3), json!(4), json!(null)],
        &[("Top N", json!(7))],
    );
    let steps = [select("Grains Parameter", "Channel")];
    let applied = apply_inputs(&model, &[], "s", &steps, Some(&state), None).unwrap();
    assert_eq!(value(&applied.model, "Top N").as_deref(), Some("7"));

    // Tableau reporting another value disproves the rule: an error naming both.
    let state = captured(
        "Grains Parameter",
        "Channel",
        &[json!(3), json!(4)],
        &[("Top N", json!(4))],
    );
    let err = apply_inputs(&model, &[], "s", &steps, Some(&state), None).unwrap_err();
    assert!(err.reason.contains("set `Top N` to 7"), "{err}");
}

#[test]
fn clearing_a_selection_sets_no_parameter() {
    let (_, model) = load();
    let assign = with_action(
        &model,
        "Literal In Aggregate",
        "Area",
        "Breakdown",
        "attr",
        ParameterClearing::Assign {
            value: "s:LROOT:Client".into(),
        },
    );
    let clear = Step::ClearSelection {
        worksheet: "Literal In Aggregate".into(),
    };
    // With nothing selected, Tableau applies no clearing option: the saved value stays.
    let applied =
        apply_inputs(&assign, &[], "s", std::slice::from_ref(&clear), None, None).unwrap();
    assert_eq!(
        value(&applied.model, "Breakdown"),
        value(&model, "Breakdown")
    );
    assert!(applied.rewritten.is_empty());

    // Whether Tableau still holds a selection a parameter action took is not established.
    let state = captured(
        "Literal In Aggregate",
        "Area",
        &[],
        &[("Breakdown", json!("Client"))],
    );
    let steps = [select("Literal In Aggregate", "Area"), clear];
    let err = apply_inputs(&assign, &[], "s", &steps, Some(&state), None).unwrap_err();
    assert!(err.reason.contains("a later step clears"), "{err}");
}

/// The capture's state with no selection reported, as after a parameter action.
fn unselected(parameters: &[(&str, serde_json::Value)]) -> EffectiveState {
    serde_json::from_value(serde_json::json!({
        "activeSheet": "Board",
        "parameters": parameters.iter().map(|(name, v)| serde_json::json!({
            "name": name, "value": { "value": v, "formatted": v.to_string() },
        })).collect::<Vec<_>>(),
        "selections": [],
    }))
    .unwrap()
}

fn select_values(worksheet: &str, field: &str, values: &[&str], mode: SelectionMode) -> Step {
    Step::SelectMarks {
        worksheet: worksheet.into(),
        field: field.into(),
        values: values
            .iter()
            .map(|v| NativeValue::String((*v).into()))
            .collect(),
        mode,
    }
}

#[test]
fn with_no_selection_captured_an_action_on_the_steps_field_takes_its_value() {
    let (workbook, model) = load();
    let attr = with_action(
        &model,
        "Literal In Aggregate",
        "Area",
        "Breakdown",
        "attr",
        ParameterClearing::Keep,
    );
    let state = unselected(&[("Breakdown", json!("Area"))]);
    let step =
        |values: &[&str], mode| [select_values("Literal In Aggregate", "Area", values, mode)];
    let applied = apply_inputs(
        &attr,
        &[],
        "s",
        &step(&["Area"], SelectionMode::Replace),
        Some(&state),
        None,
    )
    .unwrap();
    assert_eq!(
        value(&applied.model, "Breakdown").as_deref(),
        Some("\"Area\"")
    );
    assert_eq!(
        query(&workbook, &applied.model, "Switch Field").group_by[0].column,
        "Area"
    );
    let refused = |model: &SemanticModel, values: &[&str], mode| {
        apply_inputs(model, &[], "s", &step(values, mode), Some(&state), None)
            .unwrap_err()
            .reason
    };
    assert!(
        refused(&attr, &["Area", "Channel"], SelectionMode::Replace).contains("2 distinct values")
    );
    assert!(refused(&attr, &["Area"], SelectionMode::Add).contains("Add"));
    let sum = with_action(
        &model,
        "Literal In Aggregate",
        "Area",
        "Breakdown",
        "sum",
        ParameterClearing::Keep,
    );
    assert!(refused(&sum, &["Area"], SelectionMode::Replace).contains("combines"));
    // An action on another field the marks carry: their values of it are not reported.
    let other = with_action(
        &model,
        "Grains Parameter",
        "Channel",
        "Breakdown",
        "attr",
        ParameterClearing::Keep,
    );
    let steps = [select_values(
        "Grains Parameter",
        "Area",
        &["North"],
        SelectionMode::Replace,
    )];
    let err = apply_inputs(&other, &[], "s", &steps, Some(&state), None).unwrap_err();
    assert!(err.reason.contains("does not select by"), "{err}");
}

#[test]
fn an_action_on_a_field_the_marks_do_not_carry_sets_nothing() {
    let (_, model) = load();
    // The worksheet shows Area only: an action on Channel does not fire.
    let model = with_action(
        &model,
        "Literal In Aggregate",
        "Channel",
        "Breakdown",
        "attr",
        ParameterClearing::Keep,
    );
    let state = captured("Literal In Aggregate", "Area", &[json!("North")], &[]);
    let steps = [select("Literal In Aggregate", "Area")];
    let applied = apply_inputs(&model, &[], "s", &steps, Some(&state), None).unwrap();
    assert_eq!(
        value(&applied.model, "Breakdown"),
        value(&load().1, "Breakdown")
    );
}

#[test]
fn two_actions_setting_one_parameter_are_refused() {
    let (_, model) = load();
    let model = with_action(
        &model,
        "Grains Parameter",
        "Area",
        "Breakdown",
        "attr",
        ParameterClearing::Keep,
    );
    let model = with_action(
        &model,
        "Grains Parameter",
        "Channel",
        "Breakdown",
        "attr",
        ParameterClearing::Keep,
    );
    let state = captured("Grains Parameter", "Area", &[json!("Area")], &[]);
    let steps = [select("Grains Parameter", "Area")];
    let err = apply_inputs(&model, &[], "s", &steps, Some(&state), None).unwrap_err();
    assert!(err.reason.contains("several parameter actions"), "{err}");
}

#[test]
fn a_selection_a_parameter_action_cannot_take_is_refused() {
    let (_, model) = load();
    let attr = with_action(
        &model,
        "Literal In Aggregate",
        "Area",
        "Breakdown",
        "attr",
        ParameterClearing::Keep,
    );
    let steps = [select("Literal In Aggregate", "Area")];
    let refused = |model: &SemanticModel, values: &[serde_json::Value]| {
        let state = captured("Literal In Aggregate", "Area", values, &[]);
        apply_inputs(model, &[], "s", &steps, Some(&state), None)
            .unwrap_err()
            .reason
    };
    assert!(refused(&attr, &[json!("Area"), json!("Channel")]).contains("2 distinct values"));
    assert!(refused(&attr, &[json!(null)]).contains("is null"));
    assert!(refused(&attr, &[json!("North")]).contains("not a member"));
    let avg = with_action(
        &model,
        "Literal In Aggregate",
        "Area",
        "Breakdown",
        "avg",
        ParameterClearing::Keep,
    );
    assert!(refused(&avg, &[json!("Area")]).contains("`avg`"));
}

/// A captured scenario of `steps`, ending in `state`, whose first step the capture records as
/// leaving `marks` selected and changing `changed`.
fn with_effect(
    steps: Vec<Step>,
    state: EffectiveState,
    marks: u64,
    changed: &[&str],
) -> rfm_ir::oracle::ScenarioCapture {
    serde_json::from_value(json!({
        "id": "s",
        "steps": steps,
        "stepEffects": [{ "step": 0, "selectedMarks": marks, "parametersChanged": changed }],
        "state": state,
        "sheets": [],
        "timings": { "totalMs": 0 },
    }))
    .unwrap()
}

#[test]
fn a_selection_a_parameter_action_took_is_known_by_the_parameters_it_changed() {
    let (workbook, model) = load();
    // Two actions of one worksheet: a selection through the Embedding API changed only one of
    // them (a capture shows it), so the change is read from the capture, not from the actions.
    let model = with_action(
        &model,
        "Literal In Aggregate",
        "Area",
        "Breakdown",
        "attr",
        ParameterClearing::Keep,
    );
    let model = with_action(
        &model,
        "Literal In Aggregate",
        "Area",
        "Top N",
        "sum",
        ParameterClearing::Keep,
    );
    let selection = || {
        vec![select_values(
            "Literal In Aggregate",
            "Area",
            &["Area"],
            SelectionMode::Replace,
        )]
    };
    let state = unselected(&[("Breakdown", json!("Area")), ("Top N", json!(10))]);
    // Without the step's record, the actions' rule applies, and `sum` cannot take the step.
    let err = apply_inputs(&model, &[], "s", &selection(), Some(&state), None).unwrap_err();
    assert!(err.reason.contains("combines"), "{err}");

    let capture = with_effect(selection(), state.clone(), 0, &["Breakdown"]);
    let applied = apply_capture(&model, &[], &capture, &CaptureContext::none(), None).unwrap();
    assert_eq!(
        value(&applied.model, "Breakdown").as_deref(),
        Some("\"Area\"")
    );
    assert_eq!(value(&applied.model, "Top N"), value(&load().1, "Top N"));
    assert!(applied.rewritten.is_empty(), "{:?}", applied.rewritten);
    assert_eq!(
        query(&workbook, &applied.model, "Switch Field").group_by[0].column,
        "Area"
    );

    // A click on the same mark: the capture records both parameters changed.
    let click = || {
        vec![Step::SelectByClick {
            worksheet: "Literal In Aggregate".into(),
            mark: rfm_ir::oracle::ClickTarget::Values(
                [("Area".to_owned(), NativeValue::String("Area".into()))].into(),
            ),
        }]
    };
    let both = unselected(&[("Breakdown", json!("Area")), ("Top N", json!(7))]);
    let capture = with_effect(click(), both.clone(), 0, &["Breakdown", "Top N"]);
    let applied = apply_capture(&model, &[], &capture, &CaptureContext::none(), None).unwrap();
    assert_eq!(value(&applied.model, "Top N").as_deref(), Some("7"));

    let refused = |capture: &rfm_ir::oracle::ScenarioCapture| {
        apply_capture(&model, &[], capture, &CaptureContext::none(), None)
            .unwrap_err()
            .reason
    };
    // A mark held, or no record of the step: a click is not modelled.
    assert!(refused(&with_effect(click(), both.clone(), 1, &["Top N"])).contains("not modelled"));
    let mut unrecorded = with_effect(click(), both.clone(), 0, &["Top N"]);
    unrecorded.step_effects.clear();
    assert!(refused(&unrecorded).contains("not modelled"));
    // A parameter no action of the worksheet sets.
    assert!(
        refused(&with_effect(click(), both.clone(), 0, &["Since"])).contains("no parameter action")
    );
    // A later step sets the parameter: the value reported is not the selection's.
    let mut steps = click();
    steps.push(set("Top N", NativeValue::Number(7.into())));
    assert!(refused(&with_effect(steps, both, 0, &["Top N"])).contains("a later step sets"));
}
