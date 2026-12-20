#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test helpers may panic"
)]
//! Filter inputs (`docs/spikes/filters.md`, "Slot forms"): the text each filter slot form
//! writes for every state a renderer must normalise the same way in both languages, what
//! `keepsAll` reads, the separator lint, and a filter control's input reaching every worksheet
//! of its filter group without changing any saved-state text.

use std::io::Cursor;

use rfm_ir::NodeId;
use rfm_ir::plan::{
    DataPlan, FilterOrigin, FilterPredicate, FilterSource, HighlightPlan, HighlightRefusal,
    InputValue, Literal, PlanInput, SourceGrain, WorksheetPlan,
};
use rfm_ir::semantic::{HighlightField, HighlighterInfo, SemanticModel, Stage};
use rfm_ir::workbook::action::ActionKind;
use rfm_ir::workbook::{SheetRef, Workbook, kind};
use rfm_plan::dax;
use rfm_plan::template::{self, Rendering};
use rfm_plan::{Experiments, NameMap, PlanOptions, plan};
use rfm_tableau::{Limits, extract, read};

const FIXTURE: &str = include_str!("fixtures/filters_variants.twb");
const HIGHLIGHT_FIXTURE: &str = include_str!("fixtures/highlight_actions.twb");
const HIGHLIGHT_CAPTIONS_FIXTURE: &str = include_str!("fixtures/highlight_captions.twb");

fn s(v: &str) -> Literal {
    Literal::String {
        value: v.to_owned(),
    }
}

fn r(v: &str) -> Literal {
    Literal::Real {
        value: v.to_owned(),
    }
}

fn i(value: i64) -> Literal {
    Literal::Integer { value }
}

fn in_(values: Vec<Literal>) -> FilterPredicate {
    FilterPredicate::members(values)
}

fn range(min: Option<Literal>, max: Option<Literal>, keep_null: bool) -> FilterPredicate {
    FilterPredicate::Range {
        min,
        max,
        keep_null,
    }
}

fn tuples(rows: Vec<Vec<Literal>>) -> FilterPredicate {
    FilterPredicate::tuples(Vec::new(), rows)
}

/// The text of the first row of the forms table whose form writes `column` and whose state is
/// `state`; `Err` with the refusal.
fn written(column: &str, state: &FilterPredicate) -> Result<String, String> {
    let row = template::filter_forms()
        .into_iter()
        .find(|f| {
            &f.state == state
                && match &f.form {
                    rfm_ir::plan::SlotForm::Members { column: c }
                    | rfm_ir::plan::SlotForm::Range { column: c, .. }
                    | rfm_ir::plan::SlotForm::MeasureRange { column: c } => c == column,
                    rfm_ir::plan::SlotForm::Tuples { columns } => columns.join(", ") == column,
                    rfm_ir::plan::SlotForm::Literal
                    | rfm_ir::plan::SlotForm::RankEnds { .. }
                    | rfm_ir::plan::SlotForm::MemberCondition { .. } => false,
                }
        })
        .unwrap_or_else(|| panic!("no row for {column} {state:?}"));
    row.dax.ok_or_else(|| row.refused.unwrap_or_default())
}

#[test]
fn a_filter_slot_writes_each_state_in_one_order_of_text() {
    let area = "'Shop'[Area]";
    // Strings by their UTF-8 bytes: U+FF5E before U+1F600, which UTF-16 units order the
    // other way; upper case before lower case.
    assert_eq!(
        written(area, &in_(vec![s("\u{1F600}"), s("\u{FF5E}")])).unwrap(),
        "TREATAS({\"\u{FF5E}\", \"\u{1F600}\"}, 'Shop'[Area])"
    );
    assert_eq!(
        written(area, &in_(vec![s("a"), s("A"), s("b"), s("B")])).unwrap(),
        "TREATAS({\"A\", \"B\", \"a\", \"b\"}, 'Shop'[Area])"
    );
    // Duplicates once; null first, and a list with null is a condition.
    assert_eq!(
        written(
            area,
            &in_(vec![s("South"), s("North"), s("South"), s("North")])
        )
        .unwrap(),
        "TREATAS({\"North\", \"South\"}, 'Shop'[Area])"
    );
    assert_eq!(
        written(area, &in_(vec![s("North"), Literal::Null])).unwrap(),
        "FILTER(ALL('Shop'[Area]), 'Shop'[Area] IN {BLANK(), \"North\"})"
    );
    // `in []` is `empty`; `notIn []` is `all`, which no slot writes.
    assert_eq!(
        written(area, &in_(vec![])).unwrap(),
        "FILTER(ALL('Shop'[Area]), FALSE())"
    );
    assert!(written(area, &FilterPredicate::not_members(vec![])).is_err());
    assert!(written(area, &FilterPredicate::All).is_err());
    // Reals by their decimal text, integers by value, and a real not in its canonical text
    // refused.
    let rate = "'Shop'[Rate]";
    assert_eq!(
        written(rate, &in_(vec![r("10.0"), r("9.5"), r("-1.0")])).unwrap(),
        "TREATAS({(-1.0), 10.0, 9.5}, 'Shop'[Rate])"
    );
    assert!(written(rate, &in_(vec![r("1.50")])).is_err());
    assert!(written(rate, &in_(vec![r("10")])).is_err());
    assert_eq!(
        written("'Shop'[Units]", &in_(vec![i(3), i(-10), i(-2), i(3)])).unwrap(),
        "TREATAS({(-10), (-2), 3}, 'Shop'[Units])"
    );
    // Dates by their ISO text; a date with no DAX literal refused.
    let date = |v: &str| Literal::Date {
        value: v.to_owned(),
    };
    assert_eq!(
        written(
            "'Shop'[Sold On]",
            &in_(vec![
                date("2024-02-29"),
                date("2000-01-01"),
                date("2023-12-31")
            ])
        )
        .unwrap(),
        "TREATAS({DATE(2000, 1, 1), DATE(2023, 12, 31), DATE(2024, 2, 29)}, 'Shop'[Sold On])"
    );
    assert!(written("'Shop'[Sold On]", &in_(vec![date("1899-12-31")])).is_err());
    // A range: null kept or not, one end open; a minimum above the maximum refused.
    let amount = "'Shop'[Amount]";
    assert_eq!(
        written(amount, &range(Some(r("-1.0")), Some(r("9.5")), true)).unwrap(),
        "FILTER(ALL('Shop'[Amount]), ISBLANK('Shop'[Amount]) || ('Shop'[Amount] >= (-1.0) && 'Shop'[Amount] <= 9.5))"
    );
    assert_eq!(
        written(amount, &range(None, Some(r("9.5")), false)).unwrap(),
        "FILTER(ALL('Shop'[Amount]), NOT ISBLANK('Shop'[Amount]) && 'Shop'[Amount] <= 9.5)"
    );
    assert!(written(amount, &range(Some(r("9.5")), Some(r("-1.0")), false)).is_err());
    assert!(written(amount, &range(None, None, true)).is_err());
    assert!(written(amount, &in_(vec![r("1.0")])).is_err());
    // A measure range writes the condition alone.
    assert_eq!(
        written("[@m1]", &range(Some(r("10.0")), Some(r("90.0")), false)).unwrap(),
        "NOT ISBLANK([@m1]) && [@m1] >= 10.0 && [@m1] <= 90.0"
    );
    assert_eq!(
        written("[@m1]", &FilterPredicate::Empty).unwrap(),
        "FALSE()"
    );
    // Tuples sorted and once; a tuple with a null, or of another width, refused.
    let pair = "'Shop'[Area], 'Shop'[Units]";
    assert_eq!(
        written(
            pair,
            &tuples(vec![
                vec![s("South"), i(1)],
                vec![s("North"), i(2)],
                vec![s("North"), i(-1)],
                vec![s("South"), i(1)],
            ])
        )
        .unwrap(),
        "TREATAS({(\"North\", (-1)), (\"North\", 2), (\"South\", 1)}, 'Shop'[Area], 'Shop'[Units])"
    );
    assert!(written(pair, &tuples(vec![vec![s("North"), Literal::Null]])).is_err());
    assert!(written(pair, &tuples(vec![vec![s("North")]])).is_err());
    assert!(written(pair, &in_(vec![s("North")])).is_err());
}

#[test]
fn every_written_state_is_its_normal_forms_text_and_leaves_no_separator() {
    let forms = template::filter_forms();
    assert!(forms.len() > 80, "{}", forms.len());
    for f in &forms {
        let Some(text) = &f.dax else {
            assert!(f.refused.is_some(), "{f:?}");
            continue;
        };
        let normal = f.normalised.as_ref().unwrap();
        assert_eq!(dax::normalised(normal).as_ref(), Ok(normal), "{f:?}");
        assert_eq!(
            dax::form_text(&f.form, normal, "state").unwrap(),
            *text,
            "{f:?}"
        );
        assert_eq!(template::separator_fault(text), None, "{f:?}");
    }
    insta::assert_json_snapshot!("filter_forms", forms);
}

#[test]
fn keeps_all_reads_the_normalised_predicate_alone() {
    let keeps = |p: FilterPredicate| dax::keeps_all(&dax::normalised(&p).unwrap());
    assert!(keeps(FilterPredicate::All));
    assert!(keeps(FilterPredicate::not_members(vec![])));
    assert!(keeps(range(None, None, true)));
    assert!(!keeps(range(None, None, false)));
    assert!(!keeps(FilterPredicate::Empty));
    assert!(!keeps(in_(vec![])));
    assert!(!keeps(FilterPredicate::not_members(vec![Literal::Null])));
}

#[test]
fn the_separator_lint_finds_each_separator_left_alone() {
    assert_eq!(template::separator_fault("f(a, b)"), None);
    assert_eq!(template::separator_fault("f(a,\n    )"), Some(",)"));
    assert_eq!(template::separator_fault("f(\n    , b)"), Some("(,"));
    assert_eq!(template::separator_fault("(a && )"), Some("&& )"));
    assert_eq!(template::separator_fault("a && b"), None);
}

/// The fixture with `Control All`'s Channel filter in filter group 9, and when `shared`, a
/// second worksheet `Control Shared` (the same view, with no control) whose Channel filter is
/// in the same group.
fn grouped(shared: bool) -> String {
    let open = "<filter class='categorical' column='[federated.shop].[none:Channel:nk]'>";
    let start = FIXTURE.find("<worksheet name='Control All'>").unwrap();
    let end = start + FIXTURE[start..].find("</worksheet>").unwrap() + "</worksheet>".len();
    let sheet = FIXTURE[start..end].replacen(
        open,
        "<filter class='categorical' column='[federated.shop].[none:Channel:nk]' filter-group='9'>",
        1,
    );
    assert_ne!(sheet, FIXTURE[start..end]);
    let copy = sheet.replacen("'Control All'", "'Control Shared'", 1);
    let copy = if shared {
        copy
    } else {
        copy.replacen(" filter-group='9'", "", 1)
    };
    let xml = format!(
        "{}{}\n    {}{}",
        &FIXTURE[..start],
        sheet,
        copy,
        &FIXTURE[end..]
    );
    let window = "<window class='worksheet' hidden='true' name='Control All' />";
    let zone = "<zone h='3125' id='20' name='Control All' w='100000' x='0' y='56250' />";
    assert!(xml.contains(window) && xml.contains(zone));
    xml.replacen(
        window,
        &format!(
            "{window}\n    {}",
            window.replace("Control All", "Control Shared")
        ),
        1,
    )
    .replacen(
        zone,
        &format!(
            "{zone}\n          {}",
            zone.replace("Control All", "Control Shared")
                .replace("id='20'", "id='90'")
        ),
        1,
    )
}

/// The fixture with two list parameters of five values, `Pick` and `Pick Two`, the
/// dimensions `Tag` and `Label` whose values each decides, and an action on all fields from
/// `Tag Source` (which shows `Tag`) to `Tag Target` (which shows `Label`).
fn parameter_action() -> String {
    let members: String = (1..=5)
        .map(|v| format!("\n          <member value='{v}' />"))
        .collect();
    let parameter = |n: u8, caption: &str| {
        format!(
            "<column caption='{caption}' datatype='integer' name='[Parameter {n}]' param-domain-type='list' role='measure' type='quantitative' value='1'>
        <calculation class='tableau' formula='1' />
        <members>{members}
        </members>
      </column>"
        )
    };
    let parameters = format!(
        "<datasources>
    <datasource hasconnection='false' inline='true' name='Parameters' version='18.1'>
      {}
      {}
    </datasource>",
        parameter(1, "Pick"),
        parameter(2, "Pick Two")
    );
    let tag =
        "<column caption='Tag' datatype='string' name='[Calc_Tag]' role='dimension' type='nominal'>
        <calculation class='tableau' formula='[Area] + STR([Parameters].[Parameter 1])' />
      </column>
      <column caption='Label' datatype='string' name='[Calc_Label]' role='dimension' type='nominal'>
        <calculation class='tableau' formula='[Channel] + STR([Parameters].[Parameter 2])' />
      </column>";
    let area = "<column datatype='string' name='[Area]' role='dimension' type='nominal' />";
    let action = "<actions>
    <action caption='Action5_PICK' name='[Action5_PICK]'>
      <activation auto-clear='true' type='on-select' />
      <source dashboard='Board' type='sheet' worksheet='Tag Source' />
      <command command='tsc:tsl-filter'>
        <param name='special-fields' value='all' />
        <param name='target' value='Tag Target' />
      </command>
    </action>";
    let sheet = |name: &str, rows: &str| {
        format!(
            "<worksheet name='{name}'>
      <table>
        <view>
          <datasources>
            <datasource caption='Shop' name='federated.shop' />
            <datasource name='Parameters' />
          </datasources>
          <datasource-dependencies datasource='Parameters'>
            <column caption='Pick' datatype='integer' name='[Parameter 1]' param-domain-type='list' role='measure' type='quantitative' value='1'>
              <calculation class='tableau' formula='1' />
            </column>
            <column caption='Pick Two' datatype='integer' name='[Parameter 2]' param-domain-type='list' role='measure' type='quantitative' value='1'>
              <calculation class='tableau' formula='1' />
            </column>
          </datasource-dependencies>
          <datasource-dependencies datasource='federated.shop'>
            {area}
            {tag}
            <column aggregation='Sum' datatype='real' name='[Amount]' role='measure' type='quantitative' />
            <column-instance column='[Area]' derivation='None' name='[none:Area:nk]' pivot='key' type='nominal' />
            <column-instance column='[Calc_Tag]' derivation='None' name='[none:Calc_Tag:nk]' pivot='key' type='nominal' />
            <column-instance column='[Calc_Label]' derivation='None' name='[none:Calc_Label:nk]' pivot='key' type='nominal' />
            <column-instance column='[Amount]' derivation='Sum' name='[sum:Amount:qk]' pivot='key' type='quantitative' />
          </datasource-dependencies>
          <aggregation value='true' />
        </view>
        <style />
        <panes>
          <pane>
            <view>
              <breakdown value='auto' />
            </view>
            <mark class='Bar' />
          </pane>
        </panes>
        <rows>[federated.shop].[{rows}]</rows>
        <cols>[federated.shop].[sum:Amount:qk]</cols>
      </table>
    </worksheet>
    "
        )
    };
    let worksheets = format!(
        "<worksheets>
    {}{}",
        sheet("Tag Source", "none:Calc_Tag:nk"),
        sheet("Tag Target", "none:Calc_Label:nk")
    );
    let window = "<window class='worksheet' hidden='true' name='Range Row' />";
    let zone = "<zone h='3125' id='6' name='Range Row' w='100000' x='0' y='12500' />";
    for part in [
        "<datasources>",
        area,
        "<actions>",
        "<worksheets>",
        window,
        zone,
    ] {
        assert!(FIXTURE.contains(part), "{part}");
    }
    FIXTURE
        .replacen("<datasources>", &parameters, 1)
        .replacen(area, &format!("{area}\n      {tag}"), 1)
        .replacen("<actions>", action, 1)
        .replacen("<worksheets>", &worksheets, 1)
        .replacen(
            window,
            &format!(
                "{window}\n    {}\n    {}",
                window.replace("Range Row", "Tag Source"),
                window.replace("Range Row", "Tag Target")
            ),
            1,
        )
        .replacen(
            zone,
            &format!(
                "{zone}\n          {}\n          {}",
                zone.replace("Range Row", "Tag Source")
                    .replace("id='6'", "id='91'"),
                zone.replace("Range Row", "Tag Target")
                    .replace("id='6'", "id='92'")
            ),
            1,
        )
}

/// An action on a field whose values a parameter decides reads one column per value: past the
/// bound on variants, the module serves every value with no selection (the action's filter
/// writes no text) and a selection at the saved value, and leaves the rest unserved.
#[test]
fn an_action_on_a_parameters_values_is_served_with_no_selection_or_at_the_saved_value() {
    let xml = parameter_action();
    let (model, names, plan) = planned(&xml);
    let w = sheet(&plan, "Tag Target");
    let m = w.module.as_ref().unwrap();
    let action = m
        .inputs
        .iter()
        .map(|u| u.input.clone())
        .find(|id| id.starts_with("action:") && id.contains("Action5_PICK"))
        .unwrap_or_else(|| panic!("{:?}", m.inputs));
    let pick = |n: u8| format!("fld:Parameters/Parameter {n}");
    let saved = template::state_of(&model, &plan.inputs, m).unwrap();
    // The state with `Pick` and `Pick Two` at `values` and the action's input at `selection`
    // (its saved state when `None`).
    let state = |values: (i64, i64), selection: Option<FilterPredicate>| {
        let mut state =
            template::State::from([(pick(1), i(values.0).into()), (pick(2), i(values.1).into())]);
        if let Some(p) = selection {
            state.insert(action.clone(), p.into());
        }
        state
    };
    let planned_at = |values: (i64, i64), selection: Option<FilterPredicate>| {
        let (in_state, options) =
            template::in_state(&model, &PlanOptions::default(), &state(values, selection)).unwrap();
        let p = rfm_plan::plan_under(
            &in_state,
            &names,
            &options,
            &Experiments::default(),
            &plan,
            &w.worksheet,
        )
        .unwrap();
        dax::query(p.query.as_ref().unwrap()).unwrap()
    };
    let at = |values: (i64, i64), selection: Option<FilterPredicate>| {
        let mut full = saved.clone();
        full.extend(state(values, selection));
        template::render(&plan.inputs, m, &full).unwrap()
    };
    let one = || Some(in_(vec![s("North1")]));
    // Every pair of values with no selection, as the planner plans it: 25 texts, past the
    // bound with a selection, 5 without.
    for values in [(1, 1), (2, 1), (5, 1), (1, 3), (4, 5)] {
        assert_eq!(
            at(values, None),
            Rendering::Query(planned_at(values, None)),
            "{values:?}"
        );
    }
    // A selection at the saved values.
    let Rendering::Query(selected) = at((1, 1), one()) else {
        panic!("a selection at the saved values is unserved");
    };
    assert!(selected.contains("\"North1\""), "{selected}");
    assert_eq!(selected, planned_at((1, 1), one()));
    // A selection after either parameter changes: unserved.
    for values in [(2, 1), (1, 2)] {
        assert_eq!(
            at(values, one()),
            Rendering::Unserved(vec!["parameter:variants".to_owned()]),
            "{values:?}"
        );
    }
}
/// The fixture with a target that saved no filter for two actions it cannot plan a filter for:
/// one on a field with a nested level-of-detail value, one on a geometry. `actions: false`
/// leaves the actions out.
fn unplannable_actions(actions: bool) -> String {
    let fields = "<column caption='Nested' datatype='string' name='[Calc_Nested]' role='dimension' type='nominal'>
        <calculation class='tableau' formula='{FIXED [Area] : MAX({INCLUDE [Channel] : MAX([Client])})}' />
      </column>
      <column datatype='spatial' name='[Shape]' role='dimension' type='nominal' />";
    let area = "<column datatype='string' name='[Area]' role='dimension' type='nominal' />";
    let action = |name: &str, source: &str| {
        format!(
            "
    <action caption='{name}' name='[{name}]'>
      <activation auto-clear='true' type='on-select' />
      <source dashboard='Board' type='sheet' worksheet='{source}' />
      <command command='tsc:tsl-filter'>
        <param name='special-fields' value='all' />
        <param name='target' value='Plain Target' />
      </command>
    </action>"
        )
    };
    let actions = if actions {
        format!(
            "<actions>{}{}",
            action("Action6_NESTED", "Nested Source"),
            action("Action7_GEO", "Geo Source")
        )
    } else {
        "<actions>".to_owned()
    };
    let sheet = |name: &str, column: &str, field: &str| {
        format!(
            "<worksheet name='{name}'>
      <table>
        <view>
          <datasources>
            <datasource caption='Shop' name='federated.shop' />
          </datasources>
          <datasource-dependencies datasource='federated.shop'>
            {column}
            <column aggregation='Sum' datatype='real' name='[Amount]' role='measure' type='quantitative' />
            <column-instance column='[{field}]' derivation='None' name='[none:{field}:nk]' pivot='key' type='nominal' />
            <column-instance column='[Amount]' derivation='Sum' name='[sum:Amount:qk]' pivot='key' type='quantitative' />
          </datasource-dependencies>
          <aggregation value='true' />
        </view>
        <style />
        <panes>
          <pane>
            <view>
              <breakdown value='auto' />
            </view>
            <mark class='Bar' />
          </pane>
        </panes>
        <rows>[federated.shop].[none:{field}:nk]</rows>
        <cols>[federated.shop].[sum:Amount:qk]</cols>
      </table>
    </worksheet>
    "
        )
    };
    let nested = fields
        .split("\n      <column datatype='spatial'")
        .next()
        .unwrap();
    let shape = "<column datatype='spatial' name='[Shape]' role='dimension' type='nominal' />";
    let worksheets = format!(
        "<worksheets>
    {}{}{}",
        sheet("Nested Source", nested, "Calc_Nested"),
        sheet("Geo Source", shape, "Shape"),
        sheet("Plain Target", area, "Area")
    );
    let window = "<window class='worksheet' hidden='true' name='Range Row' />";
    let zone = "<zone h='3125' id='6' name='Range Row' w='100000' x='0' y='12500' />";
    let names = ["Nested Source", "Geo Source", "Plain Target"];
    FIXTURE
        .replacen(area, &format!("{area}\n      {fields}"), 1)
        .replacen("<actions>", &actions, 1)
        .replacen("<worksheets>", &worksheets, 1)
        .replacen(
            window,
            &names.iter().fold(window.to_owned(), |acc, n| {
                format!("{acc}\n    {}", window.replace("Range Row", n))
            }),
            1,
        )
        .replacen(
            zone,
            &names
                .iter()
                .zip(93..)
                .fold(zone.to_owned(), |acc, (n, id)| {
                    format!(
                        "{acc}\n          {}",
                        zone.replace("Range Row", n)
                            .replace("id='6'", &format!("id='{id}'"))
                    )
                }),
            1,
        )
}

/// An action input that keeps every row is not in the saved state's query, so a target whose
/// filter for it cannot be planned plans as it would without the action; a selection is
/// unserved by the construct that blocks the filter, and the module is partial. An action on
/// a geometry is refused: no filter input holds its value, and a selection through it is
/// unserved by name (`unservedAction:noScalarType`) on an input of its own.
#[test]
fn an_action_whose_filter_cannot_be_planned_leaves_its_target_planned_and_its_selections_unserved()
{
    let (model, _, plan) = planned(&unplannable_actions(true));
    let (_, _, without) = planned(&unplannable_actions(false));
    let w = sheet(&plan, "Plain Target");
    let text = dax::query(w.query.as_ref().expect("the target plans")).unwrap();
    assert_eq!(
        text,
        dax::query(sheet(&without, "Plain Target").query.as_ref().unwrap()).unwrap()
    );
    assert!(sheet(&plan, "Nested Source").query.is_none());
    // The geometry's action is no filter input: a selection through it is unserved by name, on
    // an input of its own that the target's module leaves unserved when set.
    let geo: Vec<&str> = plan
        .inputs
        .iter()
        .map(PlanInput::id)
        .filter(|i| i.contains("Action7_GEO"))
        .collect();
    let [geo] = geo.as_slice() else {
        panic!("{geo:?}");
    };
    assert!(rfm_plan::is_unserved_action_input(geo), "{geo}");
    let geo_entries: Vec<_> = plan
        .unserved_actions
        .iter()
        .filter(|u| u.caption == "Action7_GEO")
        .collect();
    let [entry] = geo_entries.as_slice() else {
        panic!("{:?}", plan.unserved_actions);
    };
    assert_eq!(
        entry.reason,
        rfm_ir::plan::UnservedActionReason::NoScalarType
    );
    assert_eq!(entry.targets, vec![w.worksheet.clone()]);
    let geo = (*geo).to_owned();
    let id = plan
        .inputs
        .iter()
        .map(PlanInput::id)
        .find(|id| id.contains("Action6_NESTED"))
        .unwrap_or_else(|| panic!("{:?}", plan.inputs))
        .to_owned();
    let Some(PlanInput::Filter {
        default,
        value_types,
        source: FilterSource::Action { .. },
        ..
    }) = plan.inputs.iter().find(|i| i.id() == id)
    else {
        panic!("{id}");
    };
    assert_eq!(*default, FilterPredicate::All);
    assert_eq!(*value_types, vec![rfm_ir::plan::ScalarType::String]);
    let m = w.module.as_ref().unwrap();
    assert_eq!(m.status, rfm_ir::plan::ModuleStatus::Partial);
    let input = m.inputs.iter().find(|u| u.input == id).unwrap();
    assert_eq!(input.effect, rfm_ir::plan::ParameterEffectKind::Shape);
    let mut st = template::state_of(&model, &plan.inputs, m).unwrap();
    assert_eq!(
        template::render(&plan.inputs, m, &st).unwrap(),
        Rendering::Query(text.clone())
    );
    st.insert(id.clone(), InputValue::Filter(in_(vec![s("x")])));
    let Rendering::Unserved(constructs) = template::render(&plan.inputs, m, &st).unwrap() else {
        panic!("a selection is served");
    };
    assert!(
        constructs.iter().any(|c| c == "nestedLod"),
        "{constructs:?}"
    );
    // A selection through the geometry's action: unserved by name, whatever it selects.
    st.insert(id.clone(), InputValue::Filter(FilterPredicate::All));
    assert_eq!(
        template::render(&plan.inputs, m, &st).unwrap(),
        Rendering::Query(text.clone())
    );
    st.insert(geo.clone(), InputValue::Filter(FilterPredicate::Empty));
    assert_eq!(
        template::render(&plan.inputs, m, &st).unwrap(),
        Rendering::Unserved(vec!["unservedAction:noScalarType".to_owned()])
    );
    // Every other worksheet plans to the same text as without the actions.
    for w in &without.worksheets {
        let here = sheet(&plan, &w.name);
        assert_eq!(
            here.query.as_ref().map(|q| dax::query(q).unwrap()),
            w.query.as_ref().map(|q| dax::query(q).unwrap()),
            "{}",
            w.name
        );
    }
}

/// The eighth pass's rule holds for a target that saved the action's filter on its generated
/// field, as for one that saved none: saved at every member it keeps every row and is not in the
/// saved state's query, so a target whose filter on the action's field cannot be planned (here a
/// nested level-of-detail value) plans as it would without the action, and a selection is
/// unserved by the construct that blocks it.
#[test]
fn a_saved_action_filter_whose_field_cannot_be_planned_leaves_its_target_planned() {
    let area = "<column datatype='string' name='[Area]' role='dimension' type='nominal' />";
    let group = "<group caption='Action (Nested)' hidden='true' name='[Action (Calc_Nested)]' name-style='unqualified' user:auto-column='sheet_link'>
        <groupfilter function='level-members' level='[Calc_Nested]' />
      </group>";
    let saved = "<filter class='categorical' column='[federated.shop].[Action (Calc_Nested)]'>
            <groupfilter function='level-members' level='[Calc_Nested]' user:ui-action-filter='[Action6_NESTED]' user:ui-enumeration='all' user:ui-marker='enumerate' />
          </filter>
          <aggregation value='true' />";
    let xml = unplannable_actions(true).replacen(area, &format!("{area}\n      {group}"), 1);
    let at = xml.find("<worksheet name='Plain Target'>").unwrap();
    let (head, tail) = xml.split_at(at);
    let xml = format!(
        "{head}{}",
        tail.replacen("<aggregation value='true' />", saved, 1)
    );
    let (model, _, plan) = planned(&xml);
    let (_, _, without) = planned(&unplannable_actions(false));
    let w = sheet(&plan, "Plain Target");
    let text = dax::query(
        w.query
            .as_ref()
            .unwrap_or_else(|| panic!("the target plans: {:?}", w.blockers)),
    )
    .unwrap();
    assert_eq!(
        text,
        dax::query(sheet(&without, "Plain Target").query.as_ref().unwrap()).unwrap()
    );
    let m = w.module.as_ref().unwrap();
    assert_eq!(m.status, rfm_ir::plan::ModuleStatus::Partial);
    let id = "action:filter:Plain Target/1";
    assert!(
        m.inputs.iter().any(|u| u.input == id),
        "{:?}",
        m.inputs.iter().map(|u| &u.input).collect::<Vec<_>>()
    );
    let mut st = template::state_of(&model, &plan.inputs, m).unwrap();
    assert_eq!(
        template::render(&plan.inputs, m, &st).unwrap(),
        Rendering::Query(text)
    );
    st.insert(id.to_owned(), InputValue::Filter(in_(vec![s("x")])));
    let Rendering::Unserved(constructs) = template::render(&plan.inputs, m, &st).unwrap() else {
        panic!("a selection is served");
    };
    assert!(
        constructs.iter().any(|c| c == "nestedLod"),
        "{constructs:?}"
    );
}

/// The fixture with an action on all fields from `Pair Source` (Area and Channel) to the
/// dashboard, and `Pair Target` holding the action's filter on both fields at every member, as
/// Tableau saves it: a `crossjoin` of each field's members, recording its action when `linked`.
/// `filter: false` leaves the filter out.
fn pair_action(filter: bool, linked: bool) -> String {
    let area = "<column datatype='string' name='[Area]' role='dimension' type='nominal' />";
    let group = "<group caption='Action (Area,Channel)' hidden='true' name='[Action (Area,Channel)]' name-style='unqualified' user:auto-column='sheet_link'>
        <groupfilter function='crossjoin'>
          <groupfilter function='level-members' level='[Area]' />
          <groupfilter function='level-members' level='[Channel]' />
        </groupfilter>
      </group>";
    let action = "<actions>
    <action caption='Action8_PAIR' name='[Action8_PAIR]'>
      <activation auto-clear='true' type='on-select' />
      <source dashboard='Board' type='sheet' worksheet='Pair Source' />
      <command command='tsc:tsl-filter'>
        <param name='special-fields' value='all' />
        <param name='target' value='Board' />
      </command>
    </action>";
    let link = if linked {
        " user:ui-action-filter='[Action8_PAIR]'"
    } else {
        ""
    };
    let saved = if filter {
        format!(
            "<filter class='categorical' column='[federated.shop].[Action (Area,Channel)]'>
            <groupfilter function='crossjoin'{link} user:ui-enumeration='all' user:ui-marker='enumerate'>
              <groupfilter function='level-members' level='[Area]' />
              <groupfilter function='level-members' level='[Channel]' />
            </groupfilter>
          </filter>"
        )
    } else {
        String::new()
    };
    let sheet = |name: &str, rows: &str, filter: &str| {
        format!(
            "<worksheet name='{name}'>
      <table>
        <view>
          <datasources>
            <datasource caption='Shop' name='federated.shop' />
          </datasources>
          <datasource-dependencies datasource='federated.shop'>
            <column datatype='string' name='[Area]' role='dimension' type='nominal' />
            <column datatype='string' name='[Channel]' role='dimension' type='nominal' />
            <column aggregation='Sum' datatype='real' name='[Amount]' role='measure' type='quantitative' />
            <column-instance column='[Area]' derivation='None' name='[none:Area:nk]' pivot='key' type='nominal' />
            <column-instance column='[Channel]' derivation='None' name='[none:Channel:nk]' pivot='key' type='nominal' />
            <column-instance column='[Amount]' derivation='Sum' name='[sum:Amount:qk]' pivot='key' type='quantitative' />
          </datasource-dependencies>
          {filter}
          <aggregation value='true' />
        </view>
        <style />
        <panes>
          <pane>
            <view>
              <breakdown value='auto' />
            </view>
            <mark class='Bar' />
          </pane>
        </panes>
        <rows>{rows}</rows>
        <cols>[federated.shop].[sum:Amount:qk]</cols>
      </table>
    </worksheet>
    "
        )
    };
    let worksheets = format!(
        "<worksheets>
    {}{}",
        sheet(
            "Pair Source",
            "([federated.shop].[none:Area:nk] / [federated.shop].[none:Channel:nk])",
            ""
        ),
        sheet("Pair Target", "[federated.shop].[none:Area:nk]", &saved)
    );
    let window = "<window class='worksheet' hidden='true' name='Range Row' />";
    let zone = "<zone h='3125' id='6' name='Range Row' w='100000' x='0' y='12500' />";
    let names = ["Pair Source", "Pair Target"];
    FIXTURE
        .replacen(area, &format!("{area}\n      {group}"), 1)
        .replacen("<actions>", action, 1)
        .replacen("<worksheets>", &worksheets, 1)
        .replacen(
            window,
            &names.iter().fold(window.to_owned(), |acc, n| {
                format!("{acc}\n    {}", window.replace("Range Row", n))
            }),
            1,
        )
        .replacen(
            zone,
            &names
                .iter()
                .zip(93..)
                .fold(zone.to_owned(), |acc, (n, id)| {
                    format!(
                        "{acc}\n          {}",
                        zone.replace("Range Row", n)
                            .replace("id='6'", &format!("id='{id}'"))
                    )
                }),
            1,
        )
}

/// A filter action on several fields saves, on each target, a filter on its generated field
/// whose selection is a `crossjoin` of the fields' members. Saved at every member it keeps every
/// row: the target plans as it would without it, and the filter is the action's input, a tuple
/// of the fields. Saved without the action's name, it is still not in the query, and the action
/// reaches the target through the filter the planner adds for it.
#[test]
fn a_saved_filter_of_an_action_on_several_fields_keeps_every_row_and_is_the_actions_input() {
    let (_, _, bare) = planned(&pair_action(false, false));
    let bare_text = dax::query(sheet(&bare, "Pair Target").query.as_ref().unwrap()).unwrap();
    for linked in [true, false] {
        let (model, _, plan) = planned(&pair_action(true, linked));
        let w = sheet(&plan, "Pair Target");
        let text = dax::query(
            w.query
                .as_ref()
                .unwrap_or_else(|| panic!("linked {linked}: {:?}", w.blockers)),
        )
        .unwrap();
        assert_eq!(text, bare_text, "linked {linked}");
        let m = w.module.as_ref().unwrap();
        let id = m
            .inputs
            .iter()
            .map(|u| u.input.clone())
            .find(|id| {
                id.starts_with("action:")
                    && id.contains("Pair Target")
                    && (id.ends_with("Action8_PAIR") || id.starts_with("action:filter:"))
            })
            .unwrap_or_else(|| {
                panic!(
                    "linked {linked}: {:?}",
                    m.inputs.iter().map(|u| &u.input).collect::<Vec<_>>()
                )
            });
        let expected = if linked {
            "action:filter:Pair Target/1"
        } else {
            "action:actfilter:Pair Target/Action8_PAIR"
        };
        assert_eq!(id, expected);
        let Some(PlanInput::Filter { shape, default, .. }) =
            plan.inputs.iter().find(|i| i.id() == id)
        else {
            panic!("{id}");
        };
        assert_eq!(*shape, rfm_ir::plan::FilterShape::Tuples);
        assert_eq!(*default, FilterPredicate::All);
        let mut st = template::state_of(&model, &plan.inputs, m).unwrap();
        assert_eq!(
            template::render(&plan.inputs, m, &st).unwrap(),
            Rendering::Query(text.clone())
        );
        st.insert(
            id.clone(),
            InputValue::Filter(tuples(vec![vec![s("North"), s("Web")]])),
        );
        let Rendering::Query(one) = template::render(&plan.inputs, m, &st).unwrap() else {
            panic!("a selection unserved");
        };
        assert!(
            one.contains("\"North\"") && one.contains("\"Web\""),
            "{one}"
        );
    }
}

/// A target can keep a filter on an action's generated field from before the action's fields
/// changed (here the action is on Area and Channel, the filter on the workbook's `Action (Area)`,
/// still naming the action). The action no longer sets that filter, and what the action then
/// filters on the target is not shown: the saved text does not change, the action is an input
/// of the target (of the action's two fields), and a selection is unserved by name
/// (`staleActionField`), so the module is partial.
#[test]
fn a_filter_left_from_an_actions_earlier_fields_leaves_a_selection_unserved_by_name() {
    let filter = "<filter class='categorical' column='[federated.shop].[Action (Area)]'>
            <groupfilter function='level-members' level='[Area]' user:ui-action-filter='[Action8_PAIR]' user:ui-enumeration='all' user:ui-marker='enumerate' />
          </filter>
          <aggregation value='true' />";
    let bare_xml = pair_action(false, false);
    let from = bare_xml.find("<worksheet name='Pair Target'>").unwrap();
    let at = from
        + bare_xml[from..]
            .find("<aggregation value='true' />")
            .unwrap();
    let mut xml = bare_xml.clone();
    xml.replace_range(at..at + "<aggregation value='true' />".len(), filter);
    let (_, _, bare) = planned(&bare_xml);
    let (model, _, plan) = planned(&xml);
    let w = sheet(&plan, "Pair Target");
    let text = |w: &WorksheetPlan| {
        dax::query(
            w.query
                .as_ref()
                .unwrap_or_else(|| panic!("{:?}", w.blockers)),
        )
        .unwrap()
    };
    assert_eq!(text(w), text(sheet(&bare, "Pair Target")));
    let id = "action:actfilter:Pair Target/Action8_PAIR";
    let m = w.module.as_ref().unwrap();
    assert!(m.inputs.iter().any(|u| u.input == id), "{m:?}");
    let Some(PlanInput::Filter { shape, .. }) = plan.inputs.iter().find(|i| i.id() == id) else {
        panic!("{id}");
    };
    assert_eq!(*shape, rfm_ir::plan::FilterShape::Tuples);
    assert_eq!(m.status, rfm_ir::plan::ModuleStatus::Partial);
    let mut st = template::state_of(&model, &plan.inputs, m).unwrap();
    assert_eq!(
        template::render(&plan.inputs, m, &st).unwrap(),
        Rendering::Query(text(w))
    );
    st.insert(
        id.to_owned(),
        InputValue::Filter(tuples(vec![vec![s("North"), s("Web")]])),
    );
    assert_eq!(
        template::render(&plan.inputs, m, &st).unwrap(),
        Rendering::Unserved(vec!["staleActionField".to_owned()])
    );
}

/// Rule A: an action on all fields filters on its source's dimensions less a calculation local
/// to the worksheet (and generated geometry), as Tableau's generated field shows. The source
/// here also shows a calculation typed on its shelf; the target's saved filter on
/// `Action (Area,Channel)` is the action's input, and a selection is served.
#[test]
fn an_action_on_all_fields_leaves_out_a_worksheet_local_calculation() {
    let xml = pair_action(true, true);
    let from = xml.find("<worksheet name='Pair Source'>").unwrap();
    let to = from + xml[from..].find("</worksheet>").unwrap();
    let source = xml[from..to]
        .replacen(
            "<column aggregation='Sum'",
            "<column caption='Local' datatype='string' name='[Calc_Local]' role='dimension' type='nominal'>
              <calculation class='tableau' formula='[Area] + &quot;!&quot;' />
            </column>
            <column-instance column='[Calc_Local]' derivation='None' name='[none:Calc_Local:nk]' pivot='key' type='nominal' />
            <column aggregation='Sum'",
            1,
        )
        .replacen(
            "/ [federated.shop].[none:Channel:nk])",
            "/ [federated.shop].[none:Channel:nk] / [federated.shop].[none:Calc_Local:nk])",
            1,
        );
    let mut xml = xml.clone();
    xml.replace_range(from..to, &source);
    let (model, _, plan) = planned(&xml);
    let local = model
        .fields
        .iter()
        .find(|f| f.name == "[Calc_Local]")
        .unwrap();
    assert!(local.local, "{local:?}");
    let w = sheet(&plan, "Pair Target");
    let m = w
        .module
        .as_ref()
        .unwrap_or_else(|| panic!("{:?}", w.blockers));
    let id = "action:filter:Pair Target/1";
    assert!(m.inputs.iter().any(|u| u.input == id), "{m:?}");
    assert!(
        !plan
            .inputs
            .iter()
            .any(|i| i.id() == "action:actfilter:Pair Target/Action8_PAIR"),
        "the saved filter is stale"
    );
    let mut st = template::state_of(&model, &plan.inputs, m).unwrap();
    st.insert(
        id.to_owned(),
        InputValue::Filter(tuples(vec![vec![s("North"), s("Web")]])),
    );
    let Rendering::Query(one) = template::render(&plan.inputs, m, &st).unwrap() else {
        panic!("a selection unserved");
    };
    assert!(
        one.contains("\"North\"") && one.contains("\"Web\""),
        "{one}"
    );
}

/// [`pair_action`] with the action on two sources whose fields differ (rule A6): `Pair Source`
/// shows Area and Channel, `Channel Source` Channel alone, and `Pair Target` is the one target.
/// The target holds the filter on `Action (Area,Channel)` and, when `second`, one on
/// `Action (Channel)`, both at every member and naming no action, as Tableau saves them for
/// such an action. `show_all: false` keeps the filter on clearing.
fn shape_action(show_all: bool, second: bool) -> String {
    let mut xml = pair_action(true, false);
    let from = xml.find("<worksheet name='Pair Source'>").unwrap();
    let to = from + xml[from..].find("</worksheet>").unwrap() + "</worksheet>".len();
    let channel = xml[from..to]
        .replace(
            "<worksheet name='Pair Source'>",
            "<worksheet name='Channel Source'>",
        )
        .replacen(
            "([federated.shop].[none:Area:nk] / [federated.shop].[none:Channel:nk])",
            "[federated.shop].[none:Channel:nk]",
            1,
        );
    xml.insert_str(to, &format!("\n    {channel}"));
    let window = "<window class='worksheet' hidden='true' name='Pair Source' />";
    xml = xml.replacen(
        window,
        &format!(
            "{window}\n    {}",
            window.replace("Pair Source", "Channel Source")
        ),
        1,
    );
    let zone = "<zone h='3125' id='93' name='Pair Source' w='100000' x='0' y='12500' />";
    xml = xml.replacen(
        zone,
        &format!(
            "{zone}\n          {}",
            zone.replace("Pair Source", "Channel Source")
                .replace("id='93'", "id='95'")
        ),
        1,
    );
    let group_at = xml.find("name='[Action (Area,Channel)]'").unwrap();
    let group_end = group_at + xml[group_at..].find("</group>").unwrap() + "</group>".len();
    xml.insert_str(
        group_end,
        "
      <group caption='Action (Channel)' hidden='true' name='[Action (Channel)]' name-style='unqualified' user:auto-column='sheet_link'>
        <groupfilter function='crossjoin'>
          <groupfilter function='level-members' level='[Channel]' />
        </groupfilter>
      </group>",
    );
    if second {
        let target = xml.find("<worksheet name='Pair Target'>").unwrap();
        let at = target + xml[target..].find("<aggregation value='true' />").unwrap();
        xml.insert_str(
            at,
            "<filter class='categorical' column='[federated.shop].[Action (Channel)]'>
            <groupfilter function='crossjoin' user:ui-enumeration='all' user:ui-marker='enumerate'>
              <groupfilter function='level-members' level='[Channel]' />
            </groupfilter>
          </filter>
          ",
        );
    }
    // Every other sheet of the dashboard is neither a source nor a target.
    let board = FIXTURE.find("<dashboard name='Board'").unwrap();
    let end = board + FIXTURE[board..].find("</dashboard>").unwrap();
    let mut others: Vec<&str> = FIXTURE[board..end]
        .split("<zone ")
        .skip(1)
        .filter_map(|z| z.split("name='").nth(1)?.split('\'').next())
        .collect();
    others.sort_unstable();
    others.dedup();
    let excluded = |also: &[&str]| {
        others
            .iter()
            .chain(also)
            .map(|n| format!("\n        <exclude-sheet name='{n}' />"))
            .collect::<String>()
    };
    let not_targets: Vec<&str> = others
        .iter()
        .copied()
        .chain(["Pair Source", "Channel Source"])
        .collect();
    let action_at = xml.find("<action caption='Action8_PAIR'").unwrap();
    let action_end = action_at + xml[action_at..].find("</action>").unwrap();
    let mut action = xml[action_at..action_end]
        .replacen(
            "<source dashboard='Board' type='sheet' worksheet='Pair Source' />",
            &format!(
                "<source dashboard='Board' type='sheet'>{}\n      </source>",
                excluded(&["Pair Target"])
            ),
            1,
        )
        .replacen(
            "<param name='target' value='Board' />",
            &format!(
                "<param name='exclude' value='{}' />\n        <param name='target' value='Board' />",
                not_targets.join(",")
            ),
            1,
        );
    if !show_all {
        action = action.replacen("auto-clear='true' ", "", 1);
    }
    xml.replace_range(action_at..action_end, &action);
    xml
}

/// Rule A6: an action on all fields whose sources show different fields sets, on a selection
/// on one source, the target's saved filter on that source's fields, and returns the target's
/// filter of the other source to its clearing state. Each saved filter is an input that names
/// the sources whose selection sets it; at the saved state the target plans as it would
/// without the action. Keeping the filter on clearing, or a target with no saved filter for a
/// source, stays `sourcesDiffer`.
#[test]
fn an_action_whose_sources_show_different_fields_sets_the_targets_filter_of_each_source() {
    let (_, _, bare) = planned(&pair_action(false, false));
    let bare_text = dax::query(sheet(&bare, "Pair Target").query.as_ref().unwrap()).unwrap();
    let (model, _, plan) = planned(&shape_action(true, true));
    assert!(
        !plan
            .unserved_actions
            .iter()
            .any(|u| u.caption == "Action8_PAIR"),
        "{:?}",
        plan.unserved_actions
    );
    let w = sheet(&plan, "Pair Target");
    let text = dax::query(
        w.query
            .as_ref()
            .unwrap_or_else(|| panic!("{:?}", w.blockers)),
    )
    .unwrap();
    assert_eq!(text, bare_text);
    let action = plan
        .actions
        .iter()
        .find(|a| a.caption == "Action8_PAIR")
        .unwrap();
    let mut writes: Vec<(String, Vec<String>, Vec<String>)> = action
        .writes
        .iter()
        .map(|w| {
            (
                w.input.clone(),
                w.fields.iter().map(|f| f.as_str().to_owned()).collect(),
                w.sources.iter().map(|s| s.as_str().to_owned()).collect(),
            )
        })
        .collect();
    writes.sort();
    assert_eq!(writes.len(), 2, "{writes:?}");
    let pair = writes.iter().find(|w| w.1.len() == 2).unwrap();
    let one = writes.iter().find(|w| w.1.len() == 1).unwrap();
    assert!(
        pair.2.len() == 1 && pair.2[0].ends_with("Pair Source"),
        "{pair:?}"
    );
    assert!(
        one.2.len() == 1 && one.2[0].ends_with("Channel Source"),
        "{one:?}"
    );
    // Every source's grain lists the fields of its own source's shape.
    for source in &action.sources {
        let width = if source.worksheet.as_str().ends_with("Pair Source") {
            2
        } else {
            1
        };
        assert!(
            source.grains.iter().all(|g| g.columns.len() == width),
            "{source:?}"
        );
    }
    let m = w.module.as_ref().unwrap();
    let mut st = template::state_of(&model, &plan.inputs, m).unwrap();
    assert_eq!(
        template::render(&plan.inputs, m, &st).unwrap(),
        Rendering::Query(text.clone())
    );
    st.insert(
        pair.0.clone(),
        InputValue::Filter(tuples(vec![vec![s("North"), s("Web")]])),
    );
    let Rendering::Query(by_pair) = template::render(&plan.inputs, m, &st).unwrap() else {
        panic!("a selection on the first source unserved");
    };
    assert!(
        by_pair.contains("\"North\"") && by_pair.contains("\"Web\""),
        "{by_pair}"
    );
    st.insert(pair.0.clone(), InputValue::Filter(FilterPredicate::All));
    st.insert(one.0.clone(), InputValue::Filter(in_(vec![s("Store")])));
    let Rendering::Query(by_channel) = template::render(&plan.inputs, m, &st).unwrap() else {
        panic!("a selection on the second source unserved");
    };
    assert!(
        by_channel.contains("\"Store\"") && !by_channel.contains("\"North\""),
        "{by_channel}"
    );
    for (xml, case) in [
        (shape_action(false, true), "keep filtered"),
        (shape_action(true, false), "no saved filter for a source"),
    ] {
        let (_, _, plan) = planned(&xml);
        let unserved = plan
            .unserved_actions
            .iter()
            .find(|u| u.caption == "Action8_PAIR")
            .unwrap_or_else(|| panic!("{case}: {:?}", plan.unserved_actions));
        assert_eq!(
            unserved.reason,
            rfm_ir::plan::UnservedActionReason::SourcesDiffer,
            "{case}: {}",
            unserved.detail
        );
    }
}
/// [`pair_action`] with no saved filter, its source showing `shelf` (instances of `Sold On`,
/// declared by `instances`) instead of Area and Channel, and the data source's date options
/// `options` (none when empty).
fn date_action(instances: &str, shelf: &str, options: &str) -> String {
    let bare_xml = pair_action(false, false);
    let from = bare_xml.find("<worksheet name='Pair Source'>").unwrap();
    let to = from + bare_xml[from..].find("</worksheet>").unwrap();
    let source = bare_xml[from..to]
        .replacen(
            "<column aggregation='Sum'",
            &format!(
                "<column datatype='date' name='[Sold On]' role='dimension' type='ordinal' />
            {instances}
            <column aggregation='Sum'"
            ),
            1,
        )
        .replacen(
            "([federated.shop].[none:Area:nk] / [federated.shop].[none:Channel:nk])",
            shelf,
            1,
        );
    let mut xml = bare_xml;
    xml.replace_range(from..to, &source);
    if options.is_empty() {
        xml
    } else {
        xml.replacen(
            "<extract count='-1'",
            &format!("{options}\n      <extract count='-1'"),
            1,
        )
    }
}

/// An action on all fields whose source shows a date part or truncation of a date (here the
/// month of `Sold On`, then its month truncation) filters each target on that derivation of
/// its own `Sold On` (rule A5): the input holds the part's integers or the truncated dates. At
/// the saved state the target plans as it would without the action, and a selection filters
/// it on the derived column.
#[test]
fn an_action_whose_source_shows_a_date_part_filters_its_targets_on_that_part() {
    let (_, _, bare) = planned(&pair_action(false, false));
    let bare_text = dax::query(sheet(&bare, "Pair Target").query.as_ref().unwrap()).unwrap();
    let date = |v: &str| Literal::Date {
        value: v.to_owned(),
    };
    for (derivation, prefix, value_type, value, column) in [
        (
            "Month",
            "mn",
            rfm_ir::plan::ScalarType::Integer,
            i(3),
            "'Shop'[Sold On (Month)]",
        ),
        (
            "Month-Trunc",
            "tmn",
            rfm_ir::plan::ScalarType::Date,
            date("2024-03-01"),
            "'Shop'[Sold On (Start of Month)]",
        ),
    ] {
        let instance = format!(
            "<column-instance column='[Sold On]' derivation='{derivation}' name='[{prefix}:Sold On:ok]' pivot='key' type='ordinal' />"
        );
        let xml = date_action(
            &instance,
            &format!("[federated.shop].[{prefix}:Sold On:ok]"),
            "",
        );
        let (model, _, plan) = planned(&xml);
        assert!(
            !plan
                .unserved_actions
                .iter()
                .any(|u| u.caption == "Action8_PAIR"),
            "{derivation}: {:?}",
            plan.unserved_actions
        );
        let w = sheet(&plan, "Pair Target");
        let text = dax::query(
            w.query
                .as_ref()
                .unwrap_or_else(|| panic!("{:?}", w.blockers)),
        )
        .unwrap();
        assert_eq!(text, bare_text, "{derivation}");
        let id = "action:actfilter:Pair Target/Action8_PAIR";
        let Some(input) = plan.inputs.iter().find(|i| i.id() == id) else {
            panic!("{derivation}: {:?}", plan.inputs);
        };
        let PlanInput::Filter {
            default,
            value_types,
            ..
        } = input
        else {
            unreachable!()
        };
        assert_eq!(*default, FilterPredicate::All, "{derivation}");
        assert_eq!(*value_types, vec![value_type], "{derivation}");
        let m = w.module.as_ref().unwrap();
        let mut st = template::state_of(&model, &plan.inputs, m).unwrap();
        assert_eq!(
            template::render(&plan.inputs, m, &st).unwrap(),
            Rendering::Query(text.clone()),
            "{derivation}"
        );
        st.insert(
            input.id().to_owned(),
            InputValue::Filter(in_(vec![value.clone()])),
        );
        let Rendering::Query(one) = template::render(&plan.inputs, m, &st).unwrap() else {
            panic!("{derivation}: a selection unserved");
        };
        assert!(one.contains(column) && one != text, "{derivation}: {one}");
        // The deviation filters the date itself: the selection's text reads no derived column.
        let raw = read(
            Cursor::new(xml.replace("\r\n", "\n").as_bytes()),
            "Filters.twb",
            &Limits::default(),
        )
        .unwrap();
        let workbook = extract(&raw).unwrap().workbook;
        let options = PlanOptions {
            deviation: Some(rfm_plan::Deviation::ActionDatePartIgnored),
            ..PlanOptions::default()
        };
        let deviated = rfm_plan::plan(&model, &NameMap::synthetic(&workbook), &options).plan;
        let m = sheet(&deviated, "Pair Target").module.as_ref().unwrap();
        let mut st = template::state_of(&model, &deviated.inputs, m).unwrap();
        st.insert(id.to_owned(), InputValue::Filter(in_(vec![value])));
        let Rendering::Query(wrong) = template::render(&deviated.inputs, m, &st).unwrap() else {
            panic!("{derivation}: a deviated selection unserved");
        };
        assert!(
            !wrong.contains(column) && wrong.contains("'Shop'[Sold On]"),
            "{derivation}: {wrong}"
        );
    }
}

/// A target's saved filter on an action's generated field built from a date part
/// (`Action (MONTH(Sold On))`, whose level is `[mn:Sold On:ok]`) is the action's input when the
/// source shows that part, and a selection of months is served; built from another part (the
/// year) it is stale, and a selection is unserved by name.
#[test]
fn a_saved_filter_on_a_generated_field_of_a_date_part_is_the_input_when_the_parts_agree() {
    let (_, _, bare) = planned(&pair_action(false, false));
    let bare_text = dax::query(sheet(&bare, "Pair Target").query.as_ref().unwrap()).unwrap();
    let month = "<column-instance column='[Sold On]' derivation='Month' name='[mn:Sold On:ok]' pivot='key' type='ordinal' />";
    for (level, served) in [("mn", true), ("yr", false)] {
        let group = format!(
            "<group caption='Action (MONTH(Sold On))' hidden='true' name='[Action (MONTH(Sold On))]' name-style='unqualified' user:auto-column='sheet_link'>
        <groupfilter function='crossjoin'>
          <groupfilter function='level-members' level='[{level}:Sold On:ok]' />
        </groupfilter>
      </group>
      <extract count='-1'"
        );
        let filter = format!(
            "<filter class='categorical' column='[federated.shop].[Action (MONTH(Sold On))]'>
            <groupfilter function='level-members' level='[{level}:Sold On:ok]' user:ui-action-filter='[Action8_PAIR]' user:ui-enumeration='all' user:ui-marker='enumerate' />
          </filter>
          <aggregation value='true' />"
        );
        let mut xml = date_action(month, "[federated.shop].[mn:Sold On:ok]", "").replacen(
            "<extract count='-1'",
            &group,
            1,
        );
        let from = xml.find("<worksheet name='Pair Target'>").unwrap();
        let at = from + xml[from..].find("<aggregation value='true' />").unwrap();
        xml.replace_range(at..at + "<aggregation value='true' />".len(), &filter);
        let (model, _, plan) = planned(&xml);
        let w = sheet(&plan, "Pair Target");
        let text = dax::query(
            w.query
                .as_ref()
                .unwrap_or_else(|| panic!("{level}: {:?}", w.blockers)),
        )
        .unwrap();
        assert_eq!(text, bare_text, "{level}");
        let m = w.module.as_ref().unwrap();
        let id = if served {
            "action:filter:Pair Target/1"
        } else {
            "action:actfilter:Pair Target/Action8_PAIR"
        };
        assert!(
            m.inputs.iter().any(|u| u.input == id),
            "{level}: {:?}",
            m.inputs.iter().map(|u| &u.input).collect::<Vec<_>>()
        );
        let mut st = template::state_of(&model, &plan.inputs, m).unwrap();
        assert_eq!(
            template::render(&plan.inputs, m, &st).unwrap(),
            Rendering::Query(text.clone()),
            "{level}"
        );
        st.insert(id.to_owned(), InputValue::Filter(in_(vec![i(3)])));
        let rendered = template::render(&plan.inputs, m, &st).unwrap();
        if served {
            let Rendering::Query(one) = rendered else {
                panic!("a selection unserved: {rendered:?}");
            };
            assert!(one.contains("'Shop'[Sold On (Month)]"), "{one}");
        } else {
            assert_eq!(
                rendered,
                Rendering::Unserved(vec!["staleActionField".to_owned()])
            );
        }
    }
}

/// An action on all fields whose source shows a derivation of a date that rule A5 does not take
/// is refused, and the target plans as it would without it: the month and year of a date, two
/// parts of one date, and a week part whose start of week the planner does not know.
#[test]
fn an_action_on_a_date_derivation_rule_a5_does_not_take_is_unserved() {
    let (_, _, bare) = planned(&pair_action(false, false));
    let bare_text = dax::query(sheet(&bare, "Pair Target").query.as_ref().unwrap()).unwrap();
    let instance = |derivation: &str, prefix: &str| {
        format!(
            "<column-instance column='[Sold On]' derivation='{derivation}' name='[{prefix}:Sold On:ok]' pivot='key' type='ordinal' />"
        )
    };
    let cases = [
        (
            "month and year",
            instance("MY", "my"),
            "[federated.shop].[my:Sold On:ok]".to_owned(),
            "",
        ),
        (
            "two parts",
            format!("{}\n{}", instance("Year", "yr"), instance("Month", "mn")),
            "([federated.shop].[yr:Sold On:ok] / [federated.shop].[mn:Sold On:ok])".to_owned(),
            "",
        ),
        (
            "unknown start of week",
            instance("Week", "wk"),
            "[federated.shop].[wk:Sold On:ok]".to_owned(),
            "<date-options start-of-week='funday' />",
        ),
    ];
    for (case, instances, shelf, options) in cases {
        let (_, _, plan) = planned(&date_action(&instances, &shelf, options));
        let pair: Vec<_> = plan
            .unserved_actions
            .iter()
            .filter(|u| u.caption == "Action8_PAIR")
            .collect();
        let [entry] = pair.as_slice() else {
            panic!("{case}: {:?}", plan.unserved_actions);
        };
        assert_eq!(
            entry.reason,
            rfm_ir::plan::UnservedActionReason::DatePart,
            "{case}"
        );
        let w = sheet(&plan, "Pair Target");
        assert!(entry.targets.contains(&w.worksheet), "{case}: {entry:?}");
        let text = dax::query(
            w.query
                .as_ref()
                .unwrap_or_else(|| panic!("{case}: {:?}", w.blockers)),
        )
        .unwrap();
        assert_eq!(text, bare_text, "{case}");
    }
}

/// An action whose source shows a date part rule A5 does not take (here the month and year of
/// `Sold On`) filters its targets on a set of that part's values, which no input holds: the
/// target plans as it would without the action, and a selection through it is unserved by name
/// (`unservedAction:datePart`) on an input of its own, so the module is partial. The plan
/// records the action and its targets, and the planner warns once, with or without modules.
#[test]
fn an_action_whose_selection_no_input_holds_is_recorded_and_its_selection_unserved_by_name() {
    let bare_xml = pair_action(false, false);
    let xml = date_action(
        "<column-instance column='[Sold On]' derivation='MY' name='[my:Sold On:ok]' pivot='key' type='ordinal' />",
        "[federated.shop].[my:Sold On:ok]",
        "",
    );
    let (_, _, bare) = planned(&bare_xml);
    let (model, names, plan) = planned(&xml);
    let w = sheet(&plan, "Pair Target");
    let text = dax::query(
        w.query
            .as_ref()
            .unwrap_or_else(|| panic!("{:?}", w.blockers)),
    )
    .unwrap();
    assert_eq!(
        text,
        dax::query(sheet(&bare, "Pair Target").query.as_ref().unwrap()).unwrap()
    );
    let pair: Vec<_> = plan
        .unserved_actions
        .iter()
        .filter(|u| u.caption == "Action8_PAIR")
        .collect();
    let [entry] = pair.as_slice() else {
        panic!("{:?}", plan.unserved_actions);
    };
    assert_eq!(entry.reason, rfm_ir::plan::UnservedActionReason::DatePart);
    assert!(entry.targets.contains(&w.worksheet), "{entry:?}");
    assert!(!entry.targets.iter().any(|t| entry.sources.contains(t)));
    let id = rfm_plan::unserved_action_input(&w.worksheet, &entry.action);
    let Some(PlanInput::Filter {
        default,
        value_types,
        source: FilterSource::Action { actions, worksheet },
        ..
    }) = plan.inputs.iter().find(|i| i.id() == id)
    else {
        panic!("{id}: {:?}", plan.inputs);
    };
    assert_eq!(*default, FilterPredicate::All);
    assert!(value_types.is_empty());
    assert_eq!(*actions, vec![entry.action.clone()]);
    assert_eq!(*worksheet, w.worksheet);
    let m = w.module.as_ref().unwrap();
    assert_eq!(m.status, rfm_ir::plan::ModuleStatus::Partial);
    let mut st = template::state_of(&model, &plan.inputs, m).unwrap();
    assert_eq!(
        template::render(&plan.inputs, m, &st).unwrap(),
        Rendering::Query(text)
    );
    st.insert(id.clone(), InputValue::Filter(FilterPredicate::Empty));
    assert_eq!(
        template::render(&plan.inputs, m, &st).unwrap(),
        Rendering::Unserved(vec!["unservedAction:datePart".to_owned()])
    );
    let options = PlanOptions::default();
    let with = rfm_plan::plan(&model, &names, &options);
    let without = rfm_plan::plan_without_modules(&model, &names, &options, &Experiments::default());
    assert_eq!(
        serde_json::to_string(&with.diagnostics).unwrap(),
        serde_json::to_string(&without.diagnostics).unwrap()
    );
    assert_eq!(without.plan.unserved_actions, plan.unserved_actions);
    let warned: Vec<_> = with
        .diagnostics
        .iter()
        .filter(|d| d.message.contains("unservedAction:datePart"))
        .collect();
    assert_eq!(warned.len(), 1, "{:?}", with.diagnostics);
}

/// The action record says, pane by pane of a planned source, which result column carries each
/// field the action filters on, and lists each input it sets with the target's fields in tuple
/// order. A pane that does not carry a field (the hole of a donut) lists it as absent, with no
/// columns: a mark from it is `fieldAbsent`, not a null; with no dimension at all it says so.
#[test]
fn an_actions_record_carries_its_sources_columns_by_pane_and_a_pane_without_a_field_as_absent() {
    use rfm_ir::NodeId;
    use rfm_ir::plan::ActionPlan;
    use rfm_ir::semantic::{ActionClearing, PaneGrain};

    let record = |plan: &DataPlan| -> ActionPlan {
        plan.actions
            .iter()
            .find(|a| a.caption == "Action8_PAIR")
            .cloned()
            .unwrap_or_else(|| panic!("{:?}", plan.actions))
    };
    let (mut model, names, plan) = planned(&pair_action(true, true));
    let source = sheet(&plan, "Pair Source");
    let action = record(&plan);
    let [selection] = action.sources.as_slice() else {
        panic!("{action:?}");
    };
    assert_eq!(selection.worksheet, source.worksheet);
    let [grain] = selection.grains.as_slice() else {
        panic!("{selection:?}");
    };
    assert!(grain.absent.is_empty(), "{grain:?}");
    let result = &source.query.as_ref().unwrap().result;
    let carried: Vec<(&str, &str)> = grain
        .columns
        .iter()
        .map(|c| {
            assert!(result.iter().any(|r| r.name == c.column), "{c:?}");
            (
                model.field(&c.field).unwrap().name.as_str(),
                c.column.as_str(),
            )
        })
        .collect();
    assert_eq!(carried.len(), 2, "{carried:?}");
    assert_eq!(carried[0].0, "[Area]");
    assert_eq!(carried[1].0, "[Channel]");
    let target = sheet(&plan, "Pair Target");
    let write = action
        .writes
        .iter()
        .find(|w| w.target == target.worksheet)
        .unwrap_or_else(|| panic!("{action:?}"));
    assert_eq!(write.input, "action:filter:Pair Target/1");
    let fields: Vec<&NodeId> = grain.columns.iter().map(|c| &c.field).collect();
    assert_eq!(write.fields.iter().collect::<Vec<_>>(), fields);
    assert_eq!(write.clearing, Some(ActionClearing::ShowAll));
    assert!(
        action
            .writes
            .iter()
            .all(|w| plan.inputs.iter().any(|i| i.id() == w.input)),
        "every write is an input of the plan"
    );

    // Two drawn panes of the source (pane 0 is the marks card for all panes): the second shows
    // no dimension.
    let ws = model
        .worksheets
        .iter_mut()
        .find(|w| w.id == source.worksheet)
        .unwrap();
    let dimensions = ws.grain.dimensions.clone();
    ws.grain.panes = vec![
        PaneGrain {
            pane: 0,
            dimensions: dimensions.clone(),
            mark: None,
            unstacked: false,
        },
        PaneGrain {
            pane: 1,
            dimensions,
            mark: None,
            unstacked: false,
        },
        PaneGrain {
            pane: 2,
            dimensions: Vec::new(),
            mark: None,
            unstacked: false,
        },
    ];
    let plan = rfm_plan::plan(&model, &names, &PlanOptions::default()).plan;
    let action = record(&plan);
    let grains = action
        .sources
        .first()
        .map(|s| s.grains.clone())
        .unwrap_or_else(|| {
            panic!(
                "the source is not planned: {:?}",
                sheet(&plan, "Pair Source").blockers
            )
        });
    let [carrying, hole] = grains.as_slice() else {
        panic!("{grains:?}");
    };
    assert_eq!(carrying.pane, 1);
    assert_eq!(carrying.columns.len(), 2, "{carrying:?}");
    assert_eq!(hole.pane, 2);
    assert!(hole.columns.is_empty(), "{hole:?}");
    assert_eq!(hole.absent.iter().collect::<Vec<_>>(), fields);
    // It has no dimension at all, so selecting its mark filters nothing in Tableau.
    assert!(hole.no_dimension && !carrying.no_dimension);
}

fn highlight_workbook(xml: &str) -> Workbook {
    let raw = read(
        Cursor::new(xml.as_bytes()),
        "Kilnglass.twb",
        &Limits::default(),
    )
    .unwrap();
    extract(&raw).unwrap().workbook
}

fn highlight(plan: &DataPlan) -> &HighlightPlan {
    let [action] = plan.highlights.as_slice() else {
        panic!("{:?}", plan.highlights);
    };
    action
}

fn worksheet_id(name: &str) -> NodeId {
    NodeId::root(kind::WORKSHEET, name)
}

#[test]
fn highlight_extractor_reads_exclusions_and_caption_order() {
    for (written, expected) in [
        ("Vitrified Hue", vec!["Vitrified Hue"]),
        (
            "Firing Moment,Vitrified Hue,Batch Texture,Cone Band",
            vec![
                "Firing Moment",
                "Vitrified Hue",
                "Batch Texture",
                "Cone Band",
            ],
        ),
    ] {
        let xml = HIGHLIGHT_FIXTURE.replace("value='Vitrified Hue'", &format!("value='{written}'"));
        let workbook = highlight_workbook(&xml);
        let ActionKind::Highlight {
            exclude,
            field_captions,
            ..
        } = &workbook.actions[0].kind
        else {
            panic!("{:?}", workbook.actions);
        };
        assert_eq!(
            exclude,
            &[
                SheetRef("Hue Brush".to_owned()),
                SheetRef("Volume Only".to_owned())
            ]
        );
        assert_eq!(field_captions, &expected);
    }
}

#[test]
fn highlight_extractor_keeps_caption_spaces() {
    let xml = HIGHLIGHT_FIXTURE.replace("value='Vitrified Hue'", "value='Kiln Site,Clay Body '");
    let workbook = highlight_workbook(&xml);
    let ActionKind::Highlight { field_captions, .. } = &workbook.actions[0].kind else {
        panic!("{:?}", workbook.actions);
    };
    assert_eq!(field_captions, &["Kiln Site", "Clay Body "]);
}

#[test]
fn highlight_resolver_applies_dashboard_exclusions() {
    let workbook = highlight_workbook(HIGHLIGHT_FIXTURE);
    let model = rfm_resolve::resolve(&workbook).model;
    let action = &model.actions[0];
    assert!(action.dashboard_target);
    assert_eq!(action.sources, [worksheet_id("Hue Brush")]);
    assert_eq!(action.targets, [worksheet_id("Twin Firing")]);
}

#[test]
fn highlight_plan_carries_source_and_both_target_panes() {
    let (model, _, plan) = planned(HIGHLIGHT_FIXTURE);
    let action = highlight(&plan);
    assert_eq!(action.id, model.actions[0].id);
    assert_eq!(action.caption, "Brush hue");
    assert!(action.refused.is_empty());
    let [field] = action.fields.as_slice() else {
        panic!("{:?}", action.fields);
    };
    assert_eq!(model.field(field).unwrap().name, "[hue_id]");
    let check_grains = |sheet_name: &str, grains: &[SourceGrain], panes: &[usize]| {
        let result = &sheet(&plan, sheet_name).query.as_ref().unwrap().result;
        assert!(grains.iter().map(|g| g.pane).eq(panes.iter().copied()));
        for grain in grains {
            assert!(grain.absent.is_empty());
            let [column] = grain.columns.as_slice() else {
                panic!("{grain:?}");
            };
            assert_eq!(&column.field, field);
            assert!(result.iter().any(|r| r.name == column.column));
        }
    };
    let [source] = action.sources.as_slice() else {
        panic!("{:?}", action.sources);
    };
    assert_eq!(source.worksheet, worksheet_id("Hue Brush"));
    check_grains("Hue Brush", &source.grains, &[0]);
    let [target] = action.targets.as_slice() else {
        panic!("{:?}", action.targets);
    };
    assert_eq!(target.worksheet, worksheet_id("Twin Firing"));
    check_grains("Twin Firing", &target.grains, &[1, 2]);
}

fn assert_highlight_refusal(xml: &str, construct: &str, reason: &str) {
    let (_, _, plan) = planned(xml);
    let action = highlight(&plan);
    assert!(action.sources.is_empty(), "{:?}", action.sources);
    assert!(action.targets.is_empty(), "{:?}", action.targets);
    let [refusal] = action.refused.as_slice() else {
        panic!("{:?}", action.refused);
    };
    assert_eq!(refusal.construct, construct);
    assert_eq!(refusal.worksheet, None);
    assert!(refusal.reason.contains(reason), "{refusal:?}");
}

#[test]
fn hover_highlight_is_refused_by_activation() {
    let xml = HIGHLIGHT_FIXTURE.replace("type='on-select'", "type='on-hover'");
    assert_highlight_refusal(&xml, "activationHover", "pointer");
}

#[test]
fn all_fields_highlight_is_refused() {
    let xml = HIGHLIGHT_FIXTURE.replace(
        "name='field-captions' value='Vitrified Hue'",
        "name='special-fields' value='all'",
    );
    assert_highlight_refusal(&xml, "highlightAllFields", "all fields");
}

#[test]
fn date_time_highlight_is_refused() {
    let xml = HIGHLIGHT_FIXTURE.replace(
        "name='field-captions' value='Vitrified Hue'",
        "name='special-fields' value='date-time'",
    );
    assert_highlight_refusal(&xml, "highlightAllFields", "date-time");
}

#[test]
fn highlight_refuses_a_month_caption() {
    let xml = HIGHLIGHT_FIXTURE.replace("value='Vitrified Hue'", "value='MONTH(Firing Moment)'");
    assert_highlight_refusal(
        &xml,
        "highlightField",
        "\"MONTH(Firing Moment)\": it is a derivation or aggregation",
    );
}

#[test]
fn highlight_refuses_an_attr_caption() {
    let xml = HIGHLIGHT_FIXTURE.replace("value='Vitrified Hue'", "value='ATTR(Vitrified Hue)'");
    assert_highlight_refusal(
        &xml,
        "highlightField",
        "\"ATTR(Vitrified Hue)\": it is a derivation or aggregation",
    );
}

#[test]
fn highlight_refuses_a_caption_with_no_field() {
    let xml = HIGHLIGHT_FIXTURE.replace("value='Vitrified Hue'", "value='Unfired Flake'");
    assert_highlight_refusal(&xml, "highlightField", "no field has that caption");
}

#[test]
fn highlight_refuses_a_caption_shared_by_several_fields() {
    let xml = HIGHLIGHT_FIXTURE.replace("caption='Cone Band'", "caption='Vitrified Hue'");
    assert_highlight_refusal(&xml, "highlightField", "several fields have that caption");
}

#[test]
fn highlight_refuses_a_caption_resolved_to_different_source_fields() {
    let xml = HIGHLIGHT_FIXTURE
        .replacen(
            "</datasources>",
            "<datasource name='federated.sparetray'>
              <column name='[sample_hue]' caption='Vitrified Hue' datatype='string' role='dimension' type='nominal' />
            </datasource></datasources>",
            1,
        )
        .replacen(
            "<datasource name='federated.kilnglass' />",
            "<datasource name='federated.kilnglass' /><datasource name='federated.sparetray' />",
            1,
        );
    assert_highlight_refusal(
        &xml,
        "highlightField",
        "the sources' data sources name it differently",
    );
}

fn highlight_caption_model() -> SemanticModel {
    rfm_resolve::resolve(&highlight_workbook(HIGHLIGHT_CAPTIONS_FIXTURE)).model
}

fn action_highlight_fields<'a>(model: &'a SemanticModel, caption: &str) -> &'a [HighlightField] {
    &model
        .actions
        .iter()
        .find(|action| action.caption.as_deref() == Some(caption))
        .unwrap()
        .highlight_fields
}

fn resolved_highlight_field(
    model: &SemanticModel,
    caption: &str,
    datasource: &str,
    name: &str,
) -> HighlightField {
    let field = model
        .fields
        .iter()
        .find(|field| field.datasource == datasource && field.name == name)
        .unwrap();
    HighlightField {
        caption: caption.to_owned(),
        field: Some(field.id.clone()),
        refusal: None,
    }
}

fn refused_highlight_field(caption: &str, reason: &str) -> HighlightField {
    HighlightField {
        caption: caption.to_owned(),
        field: None,
        refusal: Some(reason.to_owned()),
    }
}

#[test]
fn highlight_field_resolves_a_field_named_by_its_name() {
    let model = highlight_caption_model();
    assert_eq!(
        action_highlight_fields(&model, "Brush Bench"),
        [resolved_highlight_field(&model, "Bench", "A", "[Bench]")]
    );
    assert_eq!(
        action_highlight_fields(&model, "Brush Shelf Label"),
        [resolved_highlight_field(
            &model,
            "Shelf Label",
            "A",
            "[Shelf]"
        )]
    );
}

#[test]
fn highlight_field_resolves_a_blend_field_named_in_one_data_source() {
    let model = highlight_caption_model();
    assert_eq!(
        action_highlight_fields(&model, "Brush Firing Crew"),
        [resolved_highlight_field(
            &model,
            "Firing Crew",
            "B",
            "[Firing Crew]"
        )]
    );
}

#[test]
fn highlight_field_refuses_a_name_two_data_sources_give_different_fields() {
    let model = highlight_caption_model();
    assert_eq!(
        action_highlight_fields(&model, "Brush Kiln Site"),
        [refused_highlight_field(
            "Kiln Site",
            "the sources' data sources name it differently"
        )]
    );
}

#[test]
fn highlight_field_does_not_match_a_name_hidden_by_a_caption() {
    let model = highlight_caption_model();
    assert_eq!(
        action_highlight_fields(&model, "Brush Hidden Shelf Name"),
        [refused_highlight_field(
            "Shelf",
            "no field has that caption"
        )]
    );
}

#[test]
fn highlight_field_keeps_a_caption_that_ends_with_a_space() {
    let (model, _, plan) = planned(HIGHLIGHT_CAPTIONS_FIXTURE);
    assert_eq!(
        action_highlight_fields(&model, "Brush Clay Body"),
        [resolved_highlight_field(
            &model,
            "Clay Body ",
            "A",
            "[Clay]"
        )]
    );
    let action = plan
        .highlights
        .iter()
        .find(|action| action.caption == "Brush Clay Body")
        .unwrap();
    assert!(action.refused.is_empty(), "{:?}", action.refused);
}

#[test]
fn highlight_field_refuses_measure_names() {
    let model = highlight_caption_model();
    assert_eq!(
        action_highlight_fields(&model, "Brush Measure Names"),
        [refused_highlight_field(
            "Measure Names",
            "it is Measure Names or Measure Values"
        )]
    );
}

#[test]
fn highlight_field_refuses_cnt_and_cntd() {
    let model = highlight_caption_model();
    assert_eq!(
        action_highlight_fields(&model, "Brush Glaze Counts"),
        [
            refused_highlight_field("CNT(Glaze Code)", "it is a derivation or aggregation"),
            refused_highlight_field("CNTD(Glaze Code)", "it is a derivation or aggregation"),
        ]
    );
}

#[test]
fn highlight_action_naming_no_field_is_refused() {
    let xml = HIGHLIGHT_FIXTURE.replacen(
        "        <param name='field-captions' value='Vitrified Hue' />\n",
        "",
        1,
    );
    let (_, _, plan) = planned(&xml);
    let action = highlight(&plan);
    assert_eq!(
        action.refused,
        [HighlightRefusal {
            construct: "highlightField".to_owned(),
            worksheet: None,
            reason: "the action names no field".to_owned(),
        }]
    );
    assert!(action.sources.is_empty());
    assert!(action.targets.is_empty());
}

#[test]
fn highlight_refuses_a_target_whose_panes_carry_different_fields() {
    let xml = HIGHLIGHT_FIXTURE.replace(
        "<mark class='Circle' />\n            <encodings><color column='[federated.kilnglass].[none:hue_id:nk]' /></encodings>",
        "<mark class='Circle' />",
    );
    let (_, _, plan) = planned(&xml);
    let target = sheet(&plan, "Twin Firing");
    assert!(target.query.is_some(), "{:?}", target.blockers);
    let action = highlight(&plan);
    assert_eq!(action.sources.len(), 1);
    assert!(action.targets.is_empty());
    let [refusal] = action.refused.as_slice() else {
        panic!("{:?}", action.refused);
    };
    assert_eq!(refusal.construct, "highlightTarget");
    assert_eq!(refusal.worksheet.as_ref(), Some(&target.worksheet));
    assert_eq!(
        refusal.reason,
        "its panes carry different fields of the action"
    );
}

#[test]
fn highlight_target_without_any_action_field_is_kept() {
    let xml = HIGHLIGHT_FIXTURE.replace("Hue Brush,Volume Only", "Hue Brush,Twin Firing");
    let (_, _, plan) = planned(&xml);
    let action = highlight(&plan);
    assert!(action.refused.is_empty(), "{:?}", action.refused);
    let [target] = action.targets.as_slice() else {
        panic!("{:?}", action.targets);
    };
    assert_eq!(target.worksheet, worksheet_id("Volume Only"));
    assert!(!target.grains.is_empty());
    for grain in &target.grains {
        assert_eq!(grain.absent, action.fields);
        assert!(grain.columns.is_empty());
    }
}

#[test]
fn highlight_targets_a_source_that_is_also_a_target() {
    let xml = HIGHLIGHT_FIXTURE.replace("Hue Brush,Volume Only", "Volume Only");
    let (model, _, plan) = planned(&xml);
    let hue = worksheet_id("Hue Brush");
    assert!(model.actions[0].targets.contains(&hue));
    let action = highlight(&plan);
    let [source] = action.sources.as_slice() else {
        panic!("{:?}", action.sources);
    };
    assert_eq!(source.worksheet, hue);
    let [own, other] = action.targets.as_slice() else {
        panic!("{:?}", action.targets);
    };
    assert_eq!(own.worksheet, hue);
    assert_eq!(other.worksheet, worksheet_id("Twin Firing"));
    assert_eq!(own.grains, source.grains);
}

#[test]
fn highlight_keeps_a_source_that_is_not_a_target() {
    let (_, _, plan) = planned(HIGHLIGHT_FIXTURE);
    let action = highlight(&plan);
    assert_eq!(action.sources[0].worksheet, worksheet_id("Hue Brush"));
    let [target] = action.targets.as_slice() else {
        panic!("{:?}", action.targets);
    };
    assert_eq!(target.worksheet, worksheet_id("Twin Firing"));
}

#[test]
fn highlight_refuses_a_source_as_target_whose_panes_differ() {
    let xml = HIGHLIGHT_FIXTURE
        .replace("worksheet='Hue Brush'", "worksheet='Twin Firing'")
        .replace(
            "<mark class='Circle' />\n            <encodings><color column='[federated.kilnglass].[none:hue_id:nk]' /></encodings>",
            "<mark class='Circle' />",
        );
    let (_, _, plan) = planned(&xml);
    let action = highlight(&plan);
    let twin = worksheet_id("Twin Firing");
    let [source] = action.sources.as_slice() else {
        panic!("{:?}", action.sources);
    };
    assert_eq!(source.worksheet, twin);
    assert!(action.targets.is_empty());
    assert_eq!(
        action.refused,
        [HighlightRefusal {
            construct: "highlightTarget".to_owned(),
            worksheet: Some(twin),
            reason: "its panes carry different fields of the action".to_owned(),
        }]
    );
}

#[test]
fn highlighters_record_main_zones_and_window_cards_once() {
    let (model, _, plan) = planned(HIGHLIGHT_FIXTURE);
    assert_eq!(
        model.highlighters,
        [
            HighlighterInfo {
                at: NodeId::root(kind::WINDOW, "Hue Brush"),
                card: Some(1),
                worksheet: Some(worksheet_id("Hue Brush")),
            },
            HighlighterInfo {
                at: NodeId::root(kind::DASHBOARD, "Glaze Console")
                    .child(kind::ZONE, "1")
                    .child(kind::ZONE, "5"),
                card: None,
                worksheet: Some(worksheet_id("Twin Firing")),
            }
        ]
    );
    assert_eq!(plan.highlighters, model.highlighters);
}

fn planned(xml: &str) -> (SemanticModel, NameMap, DataPlan) {
    let raw = read(
        Cursor::new(xml.replace("\r\n", "\n").as_bytes()),
        "Filters.twb",
        &Limits::default(),
    )
    .unwrap();
    let workbook = extract(&raw).unwrap().workbook;
    let model = rfm_resolve::resolve(&workbook).model;
    let names = NameMap::synthetic(&workbook);
    let plan = plan(&model, &names, &PlanOptions::default()).plan;
    (model, names, plan)
}

fn sheet<'p>(plan: &'p DataPlan, name: &str) -> &'p WorksheetPlan {
    plan.worksheets
        .iter()
        .find(|w| w.name == name)
        .unwrap_or_else(|| panic!("no worksheet {name}"))
}

#[test]
fn a_controls_input_sets_every_filter_of_its_group_and_changes_no_saved_text() {
    let (model, names, plan) = planned(&grouped(true));
    let (_, _, alone) = planned(&grouped(false));
    let filters: Vec<&PlanInput> = plan
        .inputs
        .iter()
        .filter(|p| {
            matches!(
                p,
                PlanInput::Filter {
                    source: FilterSource::Control { .. },
                    ..
                }
            )
        })
        .collect();
    let [
        PlanInput::Filter {
            id,
            source: FilterSource::Control {
                group, worksheets, ..
            },
            ..
        },
    ] = filters.as_slice()
    else {
        panic!("{filters:#?}");
    };
    assert_eq!(id, "control:9");
    assert_eq!(group.as_deref(), Some("9"));
    let names_of: Vec<&str> = worksheets.iter().map(AsRef::as_ref).collect();
    assert_eq!(names_of, ["ws:Control All", "ws:Control Shared"]);

    // The control is listed on its own worksheet only; both filters are the control's.
    for (name, controls) in [("Control All", 1), ("Control Shared", 0)] {
        let w = sheet(&plan, name);
        assert_eq!(w.controls.len(), controls, "{name}");
        let q = w.query.as_ref().unwrap();
        let channel = q
            .filters
            .iter()
            .find(|f| f.column.column == "Channel")
            .unwrap();
        assert_eq!(channel.origin, FilterOrigin::Control, "{name}");
        assert_eq!(channel.interactive, controls == 1, "{name}");
        assert_eq!(
            channel.input.as_ref().map(|u| u.id.as_str()),
            Some("control:9")
        );
        // The saved state's text is the text without the group.
        assert_eq!(
            dax::query(q).unwrap(),
            dax::query(sheet(&alone, name).query.as_ref().unwrap()).unwrap(),
            "{name}"
        );
    }
    assert!(
        sheet(&alone, "Control Shared")
            .query
            .as_ref()
            .unwrap()
            .filters
            .iter()
            .all(|f| f.input.as_ref().is_none_or(|i| i.id.starts_with("action:")))
    );

    // One state of the input reaches both worksheets' modules.
    let state = |w: &WorksheetPlan| {
        let m = w.module.as_ref().unwrap();
        let mut st = template::state_of(&model, &plan.inputs, m).unwrap();
        st.insert(
            "control:9".to_owned(),
            InputValue::Filter(in_(vec![s("Web")])),
        );
        let Rendering::Query(text) = template::render(&plan.inputs, m, &st).unwrap() else {
            panic!("{} unserved", w.name);
        };
        text
    };
    for name in ["Control All", "Control Shared"] {
        let text = state(sheet(&plan, name));
        assert!(
            text.contains("TREATAS({\"Web\"}, 'Shop'[Channel])"),
            "{name}: {text}"
        );
    }
    let cases = template::conformance(
        &model,
        &names,
        (&PlanOptions::default(), &Experiments::default()),
        &plan,
        &[],
    )
    .cases;
    let shared: Vec<_> = cases
        .iter()
        .filter(|c| c.worksheet.as_ref() == "ws:Control Shared")
        .collect();
    assert!(shared.len() > 5, "{}", shared.len());
    let disagree: Vec<_> = cases.iter().filter(|c| !c.agrees()).collect();
    assert!(disagree.is_empty(), "{disagree:#?}");
}

/// A control whose group sets a member list on one worksheet and a range on another cannot set
/// both through one input: neither filter is an input, the control is refused with
/// `filterControl:groupShape`, and the saved state's text does not change.
#[test]
fn a_group_whose_filters_take_different_shapes_is_no_input_and_its_control_is_refused() {
    let xml = grouped(true);
    let members = "<filter class='categorical' column='[federated.shop].[none:Channel:nk]' filter-group='9'>\n            <groupfilter function='level-members' level='[none:Channel:nk]' user:ui-enumeration='all' user:ui-marker='enumerate' />\n          </filter>";
    let at = xml.find("<worksheet name='Control Shared'>").unwrap();
    let copy = at + xml[at..].find(members).unwrap();
    let xml = format!(
        "{}<filter class='quantitative' column='[federated.shop].[none:Channel:nk]' filter-group='9' included-values='in-range'>\n            <min>&quot;A&quot;</min>\n            <max>&quot;M&quot;</max>\n          </filter>{}",
        &xml[..copy],
        &xml[copy + members.len()..]
    );
    let (model, _, plan) = planned(&xml);
    let (alone_model, _, alone) = planned(&grouped(false));
    // Why each of the group's filters has no input, as the assembler names it on the control.
    let channel_filters = |model: &SemanticModel| -> Vec<Option<rfm_plan::NoFilterInput>> {
        model
            .filters
            .iter()
            .filter(|f| f.group.as_deref() == Some("9"))
            .map(|f| rfm_plan::no_filter_input(model, f))
            .collect()
    };
    let refused = channel_filters(&model);
    assert!(
        refused.len() == 2
            && refused
                .iter()
                .all(|r| r.map(rfm_plan::NoFilterInput::key) == Some("groupShape")),
        "{refused:?}"
    );
    let agreed = channel_filters(&alone_model);
    assert!(
        !agreed.is_empty() && agreed.iter().all(Option::is_none),
        "a group that agrees is an input: {agreed:?}"
    );
    assert!(
        plan.inputs.iter().all(|p| !matches!(
            p,
            PlanInput::Filter {
                source: FilterSource::Control { .. },
                ..
            }
        )),
        "{:#?}",
        plan.inputs
    );
    for name in ["Control All", "Control Shared"] {
        let q = sheet(&plan, name).query.as_ref().unwrap();
        let channel = q
            .filters
            .iter()
            .find(|f| f.column.column == "Channel")
            .unwrap();
        assert!(channel.input.is_none(), "{name}");
    }
    let [control] = sheet(&plan, "Control All").controls.as_slice() else {
        panic!("{:#?}", sheet(&plan, "Control All").controls);
    };
    assert!(control.input.is_none() && control.query.is_none());
    let constructs: Vec<&str> = control
        .blockers
        .iter()
        .map(|b| b.construct.as_str())
        .collect();
    assert_eq!(constructs, ["filterControl:groupShape"]);
    let q = sheet(&plan, "Control All").query.as_ref().unwrap();
    assert_eq!(
        dax::query(q).unwrap(),
        dax::query(sheet(&alone, "Control All").query.as_ref().unwrap()).unwrap()
    );
}

/// A controlled filter at a stage no control sets is no input, and why names the stage and
/// whether it is a list of members or a range; one with no stage says its stage is undecided.
#[test]
fn a_controlled_filter_at_a_stage_no_control_sets_says_which_stage() {
    let (model, _, _) = planned(&grouped(false));
    let why = |stage: Option<Stage>| -> Vec<(String, String)> {
        let mut model = model.clone();
        for f in model
            .filters
            .iter_mut()
            .filter(|f| f.group.as_deref() == Some("9"))
        {
            f.stage = stage;
        }
        model
            .filters
            .iter()
            .filter(|f| f.group.as_deref() == Some("9"))
            .filter_map(|f| rfm_plan::no_filter_input(&model, f))
            .map(|no| (no.key().to_owned(), no.message()))
            .collect()
    };
    assert!(why(Some(Stage::DimensionFilter)).is_empty());
    let table_calc = why(Some(Stage::TableCalcFilter));
    assert!(
        !table_calc.is_empty()
            && table_calc.iter().all(|w| *w
                == (
                    "stage:tableCalcFilter".to_owned(),
                    "no control sets a list of members at the filter's stage (tableCalcFilter)"
                        .to_owned()
                )),
        "{table_calc:?}"
    );
    let measure = why(Some(Stage::MeasureFilter));
    assert!(
        !measure.is_empty()
            && measure.iter().all(|w| *w
                == (
                    "stage:measureFilter".to_owned(),
                    "no control sets a list of members at the filter's stage (measureFilter)"
                        .to_owned()
                )),
        "{measure:?}"
    );
    let undecided = why(None);
    assert!(
        !undecided.is_empty() && undecided.iter().all(|(key, _)| key == "stageUndecided"),
        "{undecided:?}"
    );
}

/// The conformance states grow with the inputs, not with their product, and are bounded: the
/// size limit's state once per input, never left out; past [`template::MAX_WORKBOOK_STATES`]
/// each module keeps an equal share, its inputs taking turns; every state left out is counted,
/// by worksheet, with why.
#[test]
fn conformance_states_are_bounded_and_the_excess_is_counted() {
    let (_, _, plan) = planned(FIXTURE);
    let unbounded = |plan: &DataPlan| -> Vec<usize> {
        plan.worksheets
            .iter()
            .filter_map(|w| w.module.as_ref())
            .map(|m| template::conformance_states(&plan.inputs, m).len())
            .collect()
    };
    let (modules, excess) = template::bounded_states(&plan, &[], template::StateBounds::default());
    let kept: usize = modules.iter().map(|(_, _, s)| s.len()).sum();
    let left: usize = excess.iter().map(|e| e.states).sum();
    assert_eq!(kept + left, unbounded(&plan).iter().sum::<usize>());
    assert!(
        excess
            .iter()
            .all(|e| e.reason.starts_with("the filter size limit")),
        "{excess:?}"
    );

    // The same worksheets four times over, past bounds lowered to the fixture's size (its
    // modules are smaller than the default bounds).
    let largest = modules.iter().map(|(_, _, s)| s.len()).max().unwrap();
    assert!(largest > 4, "{largest}");
    let bounds = template::StateBounds {
        module: largest - 1,
        workbook: kept,
        min_module: 5,
    };
    let mut many = plan.clone();
    for n in 1..4 {
        for w in &plan.worksheets {
            let mut w = w.clone();
            w.name = format!("{}#{n}", w.name);
            many.worksheets.push(w);
        }
    }
    let (modules, excess) = template::bounded_states(
        &many,
        &[("captured".to_owned(), template::State::new())],
        bounds,
    );
    let share = (bounds.workbook / modules.len()).max(bounds.min_module);
    assert!(share < largest - 1, "{share}");
    let mut every_input_kept = 0;
    for (sheet, module, states) in &modules {
        assert!(states.len() <= share + 1, "{}", sheet.name);
        assert_eq!(states.last().map(|(l, _)| l.as_str()), Some("captured"));
        let all = template::conformance_states(&many.inputs, module);
        // Kept in their order, the saved state first, and every input that has a state of its
        // own keeps one (each takes its turn).
        let own = &states[..states.len() - 1];
        let mut rest = all.iter();
        assert!(
            own.iter().all(|k| rest.any(|a| a == k)),
            "{}: in order",
            sheet.name
        );
        assert_eq!(own.first(), all.first(), "{}", sheet.name);
        let saved = &all[0].1;
        let alone = |state: &template::State| {
            let changed: Vec<&String> = state
                .iter()
                .filter(|(id, v)| saved.get(*id) != Some(*v))
                .map(|(id, _)| id)
                .collect();
            (changed.len() == 1).then(|| changed[0].clone())
        };
        let inputs: std::collections::BTreeSet<String> = all
            .iter()
            .filter(|(l, _)| !l.ends_with("past the size limit"))
            .filter_map(|(_, s)| alone(s))
            .collect();
        if share > inputs.len() + 1 {
            let kept: std::collections::BTreeSet<String> =
                own.iter().filter_map(|(_, s)| alone(s)).collect();
            assert_eq!(kept, inputs, "{}: every input keeps a state", sheet.name);
            every_input_kept += 1;
        }
    }
    let kept: usize = modules.iter().map(|(_, _, s)| s.len() - 1).sum();
    let left: usize = excess.iter().map(|e| e.states).sum();
    assert_eq!(kept + left, unbounded(&many).iter().sum::<usize>());
    assert!(
        excess
            .iter()
            .any(|e| e.reason.starts_with("past the bound"))
    );
    assert!(every_input_kept > 0, "no module had room for every input");

    // Each input's state past the size limit is still checked, on one module, however tight
    // the bound.
    let sized: std::collections::BTreeSet<String> = many
        .worksheets
        .iter()
        .filter_map(|w| w.module.as_ref())
        .flat_map(|m| template::conformance_states(&many.inputs, m))
        .map(|(l, _)| l)
        .filter(|l| l.ends_with("past the size limit"))
        .collect();
    assert!(!sized.is_empty());
    let tight = template::StateBounds {
        module: 2,
        workbook: usize::MAX,
        min_module: 2,
    };
    for (modules, _) in [
        (modules, excess),
        template::bounded_states(&many, &[], tight),
    ] {
        for l in &sized {
            assert!(
                modules.iter().flat_map(|(_, _, s)| s).any(|(k, _)| k == l),
                "{l} is checked nowhere"
            );
        }
    }
}

#[test]
fn an_action_is_an_input_of_each_target_and_a_null_in_its_state_is_unserved() {
    let (model, _, plan) = planned(FIXTURE);
    // A target that saved no filter for an action that shows all values or keeps the
    // selection gets one: the action's input, keeping every row in the saved state.
    let id = "action:actfilter:Range Row/Action1_SHOW";
    let Some(PlanInput::Filter {
        shape,
        default,
        source: FilterSource::Action { actions, .. },
        ..
    }) = plan.inputs.iter().find(|i| i.id() == id)
    else {
        panic!("{:?}", plan.inputs);
    };
    assert_eq!(*shape, rfm_ir::plan::FilterShape::Members);
    assert_eq!(*default, FilterPredicate::All);
    assert_eq!(actions.len(), 1);
    // An action that excludes all values when cleared adds no filter: its saved state is not
    // known. A selection through it is unserved by name, on an input of its own.
    let exclude: Vec<&str> = plan
        .inputs
        .iter()
        .map(PlanInput::id)
        .filter(|i| i.contains("Action2_EXCLUDE"))
        .collect();
    assert!(
        !exclude.is_empty()
            && exclude
                .iter()
                .all(|i| rfm_plan::is_unserved_action_input(i)),
        "{exclude:?}"
    );
    assert!(
        plan.unserved_actions
            .iter()
            .any(|u| u.caption == "Action2_EXCLUDE"
                && u.reason == rfm_ir::plan::UnservedActionReason::Clearing),
        "{:?}",
        plan.unserved_actions
    );
    let w = sheet(&plan, "Range Row");
    let m = w.module.as_ref().unwrap();
    assert!(m.inputs.iter().any(|u| u.input == id));
    let mut st = template::state_of(&model, &plan.inputs, m).unwrap();
    let Rendering::Query(saved) = template::render(&plan.inputs, m, &st).unwrap() else {
        panic!("saved state unserved");
    };
    // The saved state's text is the plan's.
    assert_eq!(saved, dax::query(w.query.as_ref().unwrap()).unwrap());
    st.insert(id.to_owned(), InputValue::Filter(in_(vec![s("North")])));
    let Rendering::Query(one) = template::render(&plan.inputs, m, &st).unwrap() else {
        panic!("a selection unserved");
    };
    assert!(one.contains("\"North\""), "{one}");
    // A selected mark with a null: unserved, by the module's own variant.
    st.insert(
        id.to_owned(),
        InputValue::Filter(in_(vec![Literal::Null, s("North")])),
    );
    assert_eq!(
        template::render(&plan.inputs, m, &st).unwrap(),
        Rendering::Unserved(vec!["actionFilter".to_owned()])
    );
    // The selection of several fields is a tuples state, sorted and without duplicates.
    let types = [
        rfm_ir::plan::ScalarType::String,
        rfm_ir::plan::ScalarType::Integer,
    ];
    let raw = |a: &str, n: &str| vec![format!("\"{a}\""), n.to_owned()];
    assert_eq!(
        template::selection_state(&types, &[raw("b", "2"), raw("a", "10"), raw("b", "2")]).unwrap(),
        tuples(vec![vec![s("a"), i(10)], vec![s("b"), i(2)]])
    );
    assert_eq!(
        template::selection_state(&types, &[]).unwrap(),
        FilterPredicate::Empty
    );
}
