//! A query module as the app holds it ([`AppQueryModule`]), rendered for a state of its inputs:
//! what the generated `queries/<name>.ts` returns there, for the fixtures and the gates that
//! compare with the app. The planner's rules (`rfm_plan::template`), over the app's variants.

use std::collections::{BTreeMap, BTreeSet};

use rfm_ir::app::{
    AppAction, AppInput, AppQueryModule, AppVariant, Construct, QueryField, QueryFieldRole,
    QueryFieldType, QueryModule, SheetModule, ZoneRender,
};
use rfm_ir::gates::{G3Expected, LibraryLayer, SheetLayer};
use rfm_ir::oracle::{
    FailureReason, HighlightCapture, NativeValue, OracleCapture, ScenarioCapture, SelectionMode,
    Step,
};
use rfm_ir::plan::PlanInput;
use rfm_plan::template::{FILTER_SIZE, State, holds, past_size};
use rfm_validate::gates::g3::{
    G3Case, G3Click, G3Highlight, G3HighlightExpect, G3HighlightPane, G3Highlights,
};
use serde_json::Value;

/// What a module has for a state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppRendering<'m> {
    /// The query, and the result columns (by field key) that differ from the fields' own.
    Query {
        /// The text.
        text: String,
        /// The differing columns.
        columns: &'m BTreeMap<String, String>,
    },
    /// An answered state with no rows and no query.
    Empty,
    /// A state with no answer.
    Unserved {
        /// The check that names the state.
        check: String,
        /// Why.
        constructs: Vec<String>,
    },
}

/// The variant of `module` that applies to `state`: the first without a case or with a case
/// whose every test holds.
#[must_use]
pub fn select<'m>(module: &'m AppQueryModule, state: &State) -> Option<&'m AppVariant> {
    let case_holds = |case: &rfm_ir::plan::VariantCase| case.tests.iter().all(|t| holds(t, state));
    module.variants.iter().find(|v| match v {
        AppVariant::Served { when, .. } | AppVariant::Empty { when } => {
            when.is_empty() || when.iter().any(case_holds)
        }
        AppVariant::Unserved { when, .. } => when.as_ref().is_none_or(case_holds),
    })
}

/// The query of `module` (whose inputs `inputs`, the app's, describe) in `state`: unserved for
/// [`FILTER_SIZE`] when a filter's state holds more values than any query is written with,
/// before any variant, as the planner's renderer and the generated module do.
///
/// # Errors
///
/// When the module reads an input `inputs` does not have, the state has no value of an input's
/// type, no variant applies, or a slot cannot be written from the state.
pub fn render<'m>(
    inputs: &[PlanInput],
    module: &'m AppQueryModule,
    state: &State,
) -> Result<AppRendering<'m>, String> {
    let read = module
        .inputs
        .iter()
        .map(|m| {
            inputs
                .iter()
                .find(|i| i.id() == m.input)
                .ok_or_else(|| format!("the module reads {}, which is not an input", m.input))
        })
        .collect::<Result<Vec<_>, _>>()?;
    if past_size(&read, state).map_err(|e| e.to_string())? {
        let first = read
            .iter()
            .find(|i| past_size(&[**i], state).unwrap_or(false))
            .map_or("", |i| i.id());
        return Ok(AppRendering::Unserved {
            check: format!("module:{first} size"),
            constructs: vec![FILTER_SIZE.to_owned()],
        });
    }
    match select(module, state) {
        Some(AppVariant::Empty { .. }) => Ok(AppRendering::Empty),
        Some(AppVariant::Served {
            template, columns, ..
        }) => rfm_plan::dax::render(template, state)
            .map(|text| AppRendering::Query { text, columns })
            .map_err(|e| e.to_string()),
        Some(AppVariant::Unserved {
            check, constructs, ..
        }) => Ok(AppRendering::Unserved {
            check: check.clone(),
            constructs: constructs.clone(),
        }),
        None => Err("no variant applies to the state".to_owned()),
    }
}

/// Whether `state` changes an input `module` reads from `saved`.
#[must_use]
pub fn reads_change(module: &AppQueryModule, saved: &State, state: &State) -> bool {
    module
        .inputs
        .iter()
        .any(|i| saved.get(&i.input) != state.get(&i.input))
}

/// The inputs' saved state: each parameter at its default, the clock at the reading the plan was
/// made under (the reading the fixture build pins), and each filter input at its state in the
/// workbook's saved state.
#[must_use]
pub fn saved_state(input: &AppInput) -> State {
    input
        .inputs
        .iter()
        .map(|i| match &i.input {
            PlanInput::Parameter { id, default, .. } | PlanInput::Clock { id, default, .. } => {
                (id.clone(), default.clone().into())
            }
            PlanInput::Filter { id, default, .. } => (id.clone(), default.clone().into()),
        })
        .collect()
}

/// What gate G3 drives the app into and expects, per captured scenario: the inputs whose value
/// differs from the saved state, and for each query whose module reads one of them, the text its
/// module renders there (the planner's query in that state, as conformance holds), an empty answer,
/// or the unserved state; every other query must issue nothing. `states` is the inputs' state per scenario, as
/// `rfm_pipeline::scenario::input_states` computes it. A scenario of `capture` that ends with
/// marks selected on a worksheet is driven by clicking those marks in the app ([`clicks`]). A
/// scenario whose capture records a step refused by the Embedding API (`apiError`) or matching no
/// mark (`noMatch`) is not a scenario: its case is [`G3Case::refused`], and it is never judged.
///
/// # Errors
///
/// When the assembler's layer report does not name a drawn sheet on the captured dashboard.
pub fn g3_cases(
    input: &AppInput,
    states: &[(String, Result<State, String>)],
    capture: Option<&OracleCapture>,
    layers: &BTreeMap<String, SheetLayer>,
) -> Result<Vec<G3Case>, G3CaseError> {
    let saved = saved_state(input);
    let inputs: Vec<PlanInput> = input.inputs.iter().map(|i| i.input.clone()).collect();
    states
        .iter()
        .map(|(scenario, state)| {
            let captured = capture.and_then(|c| c.scenarios.iter().find(|s| s.id == *scenario));
            let empty = |refused, unknown| G3Case {
                scenario: scenario.clone(),
                refused,
                unknown,
                set: BTreeMap::new(),
                expected: BTreeMap::new(),
                clicks: Vec::new(),
                highlights: None,
            };
            // A step Tableau refused or that matched no mark leaves no user action to judge.
            if let Some(failure) = captured.and_then(|s| s.failure.as_ref()).filter(|f| {
                f.step.is_some()
                    && matches!(f.reason, FailureReason::ApiError | FailureReason::NoMatch)
            }) {
                return Ok(empty(Some(failure.clone()), None));
            }
            let state = match state {
                Ok(state) => state,
                Err(reason) => return Ok(empty(None, Some(reason.clone()))),
            };
            let clicks = match captured.map(|s| clicks(input, s)).transpose() {
                Ok(clicks) => clicks.unwrap_or_default(),
                Err(reason) => return Ok(empty(None, Some(reason))),
            };
            let highlights = captured
                .map(|s| highlight_case(input, layers, s, &clicks))
                .transpose()?
                .flatten();
            let set: BTreeMap<_, _> = state
                .iter()
                .filter(|(id, value)| saved.get(*id) != Some(*value))
                .map(|(id, value)| (id.clone(), value.clone()))
                .collect();
            let expected = input
                .queries
                .iter()
                .filter_map(|q| Some((q, q.module.as_ref()?)))
                .filter(|(_, module)| {
                    (!set.is_empty() || highlights.is_none()) && reads_change(module, &saved, state)
                })
                .map(|(q, module)| {
                    let expected = match render(&inputs, module, state) {
                        Ok(AppRendering::Query { text, .. }) => G3Expected::Query { text },
                        Ok(AppRendering::Empty) => G3Expected::Empty,
                        Ok(AppRendering::Unserved { constructs, .. }) => {
                            G3Expected::Unserved { constructs }
                        }
                        Err(reason) => G3Expected::NotRun {
                            reason: format!("the module cannot be rendered in the state: {reason}"),
                        },
                    };
                    (q.name.clone(), expected)
                })
                .collect();
            Ok(G3Case {
                scenario: scenario.clone(),
                refused: None,
                unknown: None,
                set,
                expected,
                clicks,
                highlights,
            })
        })
        .collect()
}

/// A G3 case cannot be assembled from the emitted app's layer report.
#[derive(Debug, thiserror::Error)]
#[error("the assembler's layer report has no entry for drawn worksheet `{worksheet}`")]
pub struct G3CaseError {
    worksheet: String,
}

struct ActiveHighlight<'a> {
    source: &'a str,
    fields: &'a [Option<String>],
}

fn highlight_case(
    input: &AppInput,
    layers: &BTreeMap<String, SheetLayer>,
    scenario: &ScenarioCapture,
    clicks: &[G3Click],
) -> Result<Option<G3Highlights>, G3CaseError> {
    let Some(captured) = scenario.state.highlights.as_ref() else {
        return Ok(None);
    };
    let Some(dashboard) = input
        .dashboards
        .iter()
        .find(|d| d.name == scenario.state.active_sheet)
    else {
        return Ok(None);
    };
    let clicked: BTreeMap<_, _> = clicks
        .iter()
        .enumerate()
        .filter_map(|(index, click)| {
            input
                .sheets
                .iter()
                .find(|s| s.name == click.worksheet && s.dom_id == click.chart)
                .map(|s| (s.id.as_str(), index))
        })
        .collect();
    let reaching = active_highlights(input, &clicked);
    let omissions = clicked_omissions(input, &clicked);
    let mut charts = Vec::new();
    let mut seen = BTreeSet::new();
    for zone in &dashboard.zones {
        let ZoneRender::Sheet { sheet, .. } = &zone.content else {
            continue;
        };
        if !seen.insert(sheet) {
            continue;
        }
        let Some(sheet) = input.sheets.iter().find(|s| s.id == *sheet) else {
            continue;
        };
        let Some(chart) = sheet.chart.as_ref().filter(|_| sheet.blockers.is_empty()) else {
            continue;
        };
        let layer = layers.get(&sheet.name).ok_or_else(|| G3CaseError {
            worksheet: sheet.name.clone(),
        })?;
        if layer.layer == LibraryLayer::Placeholder {
            continue;
        }
        let entry = captured.iter().find(|h| h.worksheet == sheet.name);
        let not_chart = if chart.map.is_some() {
            Some("map")
        } else {
            (!layer.draws_chart()).then(|| layer.composite.as_deref().unwrap_or("composite"))
        };
        let expect = if let Some(layer) = not_chart {
            entry.filter(|h| h.active).map(|_| {
                G3HighlightExpect::NotEvaluable(format!(
                    "the app draws `{}` as a {layer}, which shows no highlight",
                    sheet.name
                ))
            })
        } else {
            chart_highlight(
                input,
                scenario,
                sheet,
                entry,
                clicked.contains_key(sheet.id.as_str()),
                reaching.get(sheet.id.as_str()).map_or(&[], Vec::as_slice),
                omissions.as_deref(),
            )
        };
        if let Some(expect) = expect {
            charts.push(G3Highlight {
                worksheet: sheet.name.clone(),
                chart: sheet.dom_id.clone(),
                expect,
            });
        }
    }
    charts.sort_by(|a, b| a.chart.cmp(&b.chart).then(a.worksheet.cmp(&b.worksheet)));
    Ok(Some(G3Highlights {
        dashboard: dashboard.name.clone(),
        charts,
    }))
}

fn active_highlights<'a>(
    input: &'a AppInput,
    clicked: &BTreeMap<&str, usize>,
) -> BTreeMap<&'a str, Vec<ActiveHighlight<'a>>> {
    let mut reaching: BTreeMap<_, Vec<_>> = BTreeMap::new();
    for action in &input.actions {
        let AppAction::Highlight {
            sources, targets, ..
        } = action
        else {
            continue;
        };
        let Some(source) = sources
            .iter()
            .filter_map(|s| {
                clicked
                    .get(s.sheet.as_str())
                    .map(|index| (s.sheet.as_str(), index))
            })
            .max_by_key(|(_, index)| *index)
            .map(|(source, _)| source)
        else {
            continue;
        };
        for target in targets {
            reaching
                .entry(target.sheet.as_str())
                .or_default()
                .push(ActiveHighlight {
                    source,
                    fields: &target.fields,
                });
        }
    }
    reaching
}

fn clicked_omissions(input: &AppInput, clicked: &BTreeMap<&str, usize>) -> Option<String> {
    let mut omitted: Vec<_> = input
        .sheets
        .iter()
        .filter(|s| clicked.contains_key(s.id.as_str()))
        .flat_map(|sheet| {
            sheet.omissions.iter().filter_map(move |omission| {
                let (caption, construct) = action_omission(omission)?;
                Some((sheet.name.as_str(), caption, construct))
            })
        })
        .collect();
    omitted.sort_unstable();
    (!omitted.is_empty()).then(|| {
        omitted
            .iter()
            .map(|(source, caption, construct)| {
                format!("the app leaves out the action `{caption}` ({construct}) on `{source}`")
            })
            .collect::<Vec<_>>()
            .join("; ")
    })
}

fn action_omission(omission: &rfm_ir::app::Blocker) -> Option<(&str, &str)> {
    if omission.construct != Construct::Actions {
        return None;
    }
    let (caption, rest) = omission
        .detail
        .strip_prefix("the action `")?
        .split_once("` is left out (")?;
    let (construct, _) = rest.split_once("): ")?;
    Some((caption, construct))
}

fn chart_highlight(
    input: &AppInput,
    scenario: &ScenarioCapture,
    sheet: &SheetModule,
    entry: Option<&HighlightCapture>,
    clicked: bool,
    reaching: &[ActiveHighlight<'_>],
    omissions: Option<&str>,
) -> Option<G3HighlightExpect> {
    let not_evaluable = |reason: &str| G3HighlightExpect::NotEvaluable(reason.to_owned());
    if clicked && reaching.is_empty() {
        return None;
    }
    if clicked && reaching.iter().any(|a| a.source != sheet.id.as_str()) {
        return Some(not_evaluable(
            "own selection beside another source's highlight",
        ));
    }
    if reaching.len() > 1 {
        return Some(not_evaluable("two highlight actions reach the chart"));
    }
    let action = reaching.first();
    if action.is_some_and(|a| a.fields.iter().all(Option::is_none)) {
        return Some(not_evaluable("the chart lacks the action's fields"));
    }
    if let Some(failure) = entry.and_then(|h| h.failure.as_ref()) {
        return Some(G3HighlightExpect::NotEvaluable(format!(
            "{:?}",
            failure.message
        )));
    }
    let Some(entry) = entry.filter(|h| h.active) else {
        return Some(if action.is_some() {
            not_evaluable("nothing matched")
        } else {
            G3HighlightExpect::None
        });
    };
    let Some(action) = action else {
        return Some(omissions.map_or_else(
            || G3HighlightExpect::Unexplained {
                tuples: captured_tuple_count(entry),
            },
            not_evaluable,
        ));
    };
    let captured_selection =
        input
            .sheets
            .iter()
            .find(|s| s.id.as_str() == action.source)
            .is_some_and(|source| {
                scenario.state.selections.iter().any(|s| {
                    s.worksheet == source.name && s.tables.iter().any(|t| !t.rows.is_empty())
                })
            });
    if !captured_selection {
        return Some(not_evaluable("the source's selection is not Tableau's"));
    }
    let query = input.queries.iter().find(|q| q.name == sheet.query);
    Some(highlight_tuples(entry, query).unwrap_or_else(G3HighlightExpect::NotEvaluable))
}

fn captured_tuple_count(entry: &HighlightCapture) -> usize {
    let mut distinct = Vec::new();
    for row in entry.panes.iter().flat_map(|p| &p.table.rows) {
        if !distinct.contains(&row) {
            distinct.push(row);
        }
    }
    distinct.len()
}

fn highlight_tuples(
    entry: &HighlightCapture,
    query: Option<&QueryModule>,
) -> Result<G3HighlightExpect, String> {
    let mut panes: Vec<G3HighlightPane> = Vec::new();
    let mut types = BTreeMap::new();
    for pane in &entry.panes {
        let columns = &pane.table.columns;
        let fields = columns
            .iter()
            .map(|column| {
                let id = column
                    .field_id
                    .as_deref()
                    .ok_or("a pane column has no field id")?;
                let field = query.and_then(|q| dimension(q, Some(id))).ok_or_else(|| {
                    format!("a pane column is not a dimension of the chart's query ({id})")
                })?;
                types.insert(field.key.clone(), field_type(field.value_type).to_owned());
                Ok::<_, String>(field)
            })
            .collect::<Result<Vec<_>, _>>()?;
        let mut keys: Vec<_> = fields.iter().map(|f| f.key.clone()).collect();
        keys.sort_unstable();
        keys.dedup();
        let index = panes
            .iter()
            .position(|p| p.keys == keys)
            .unwrap_or_else(|| {
                panes.push(G3HighlightPane {
                    keys,
                    tuples: Vec::new(),
                });
                panes.len() - 1
            });
        for row in &pane.table.rows {
            let tuple = fields
                .iter()
                .zip(row)
                .zip(columns)
                .map(|((field, value), column)| {
                    if matches!(value, NativeValue::NonFinite { .. }) {
                        return Err(format!(
                            "a value Tableau sends is not finite ({})",
                            column.field_name
                        ));
                    }
                    Ok((field.key.clone(), mark_value(value)))
                })
                .collect::<Result<BTreeMap<_, _>, _>>()?;
            if !panes[index].tuples.contains(&tuple) {
                panes[index].tuples.push(tuple);
            }
        }
    }
    Ok(G3HighlightExpect::Tuples {
        panes,
        types,
        null_axis: entry.null_axis_count(),
    })
}

fn dimension<'a>(query: &'a QueryModule, id: Option<&str>) -> Option<&'a QueryField> {
    let id = id?;
    query
        .fields
        .iter()
        .find(|f| f.role == QueryFieldRole::Dimension && f.tableau_id == id)
}

fn field_type(kind: QueryFieldType) -> &'static str {
    match kind {
        QueryFieldType::String => "string",
        QueryFieldType::Number => "number",
        QueryFieldType::Date => "date",
    }
}

/// The clicks that make the selections a captured scenario ends with: for each worksheet whose
/// last selection step selects marks, in the order of those steps, the marks the capture reports
/// selected on it, each by the values of its dimensions that the sheet's query returns (or, when
/// a parameter action took the selection and Tableau reports none, the step's own marks). A
/// worksheet whose last selection step clears it gets no click: the store sets what clearing
/// leaves. Nor does one whose last selection step the capture records as taken by parameter
/// actions with no mark held ([`ScenarioCapture::taken_by_parameters`]): Tableau's state is then
/// the parameters' values and no selection, which the store sets, and the scenario is judged on
/// them and the data they change.
///
/// # Errors
///
/// When a selection cannot be made by clicks: its worksheet is not drawn in the app or has no
/// planned query, the app refuses a selection there by name, or the capture does not report the
/// selected marks or a field of the sheet's query for them.
pub fn clicks(input: &AppInput, scenario: &ScenarioCapture) -> Result<Vec<G3Click>, String> {
    let mut last: Vec<(usize, &str, bool)> = Vec::new();
    for (index, step) in scenario.steps.iter().enumerate() {
        let (worksheet, selects) = match step {
            Step::SelectMarks { worksheet, .. } | Step::SelectByClick { worksheet, .. } => {
                (worksheet.as_str(), true)
            }
            Step::ClearSelection { worksheet } => (worksheet.as_str(), false),
            _ => continue,
        };
        last.retain(|(_, w, _)| *w != worksheet);
        last.push((index, worksheet, selects));
    }
    last.iter()
        .filter(|(index, _, selects)| *selects && scenario.taken_by_parameters(*index).is_none())
        .map(|&(_, worksheet, _)| click(input, scenario, worksheet))
        .collect()
}

fn click(input: &AppInput, scenario: &ScenarioCapture, worksheet: &str) -> Result<G3Click, String> {
    let sheet = input
        .sheets
        .iter()
        .find(|s| s.name == worksheet && s.chart.is_some() && s.blockers.is_empty())
        .ok_or_else(|| format!("`{worksheet}`, where the scenario selects marks, is not drawn"))?;
    let mut sets = BTreeSet::new();
    let mut filters = false;
    let selection = input.selections.iter().find(|s| s.sheet == sheet.id);
    for export in selection.map_or(&[][..], |s| &s.actions) {
        let keys: Vec<&str> = match input.actions.iter().find(|a| a.export() == export) {
            Some(AppAction::Filter { targets, .. }) => {
                filters = true;
                targets.iter().map(|t| t.filter.as_str()).collect()
            }
            Some(AppAction::Parameter { parameter, .. }) => vec![parameter.as_str()],
            Some(AppAction::Highlight { .. }) => Vec::new(),
            Some(AppAction::Refused {
                caption,
                construct,
                reason,
                ..
            }) => {
                return Err(format!(
                    "the app refuses a selection on `{worksheet}` by name: the action \
                     `{caption}` ({construct}: {reason})"
                ));
            }
            None => return Err(format!("the app has no action `{export}`")),
        };
        for key in keys {
            let found = input.inputs.iter().find(|i| i.key == key);
            sets.insert(
                found
                    .ok_or_else(|| format!("the app has no input `{key}`"))?
                    .input
                    .id()
                    .to_owned(),
            );
        }
    }
    let captured = scenario
        .state
        .selections
        .iter()
        .find(|s| s.worksheet == worksheet);
    if let Some(failure) = captured.and_then(|c| c.failure.as_ref()) {
        return Err(format!(
            "the selection on `{worksheet}` could not be read: {}",
            failure.message
        ));
    }
    let query = input
        .queries
        .iter()
        .find(|q| q.name == sheet.query)
        .ok_or_else(|| format!("the app has no query `{}`", sheet.query))?;
    if query.dax.is_none() {
        return Err(format!(
            "`{worksheet}`, where the scenario selects marks, has no planned query: the app \
             draws no marks there on live data"
        ));
    }
    let mut types = BTreeMap::new();
    let mut marks: Vec<BTreeMap<String, Value>> = Vec::new();
    for table in captured.map_or(&[][..], |c| &c.tables) {
        let fields: Vec<Option<&rfm_ir::app::QueryField>> = table
            .columns
            .iter()
            .map(|c| dimension(query, c.field_id.as_deref()))
            .collect();
        for row in &table.rows {
            let mut mark = BTreeMap::new();
            for (field, value) in fields.iter().zip(row) {
                let Some(field) = field else { continue };
                let kind = field_type(field.value_type);
                types.insert(field.key.clone(), kind.to_owned());
                mark.insert(field.key.clone(), mark_value(&value.value));
            }
            if mark.is_empty() {
                return Err(format!(
                    "a mark Tableau selected on `{worksheet}` has no dimension the sheet's query \
                     returns"
                ));
            }
            if !marks.contains(&mark) {
                marks.push(mark);
            }
        }
    }
    if marks.is_empty() {
        if filters {
            return Err(format!(
                "{} `{worksheet}`",
                rfm_ir::oracle::NO_MARK_SELECTED
            ));
        }
        marks = step_marks(query, scenario, worksheet, &mut types)?;
    }
    Ok(G3Click {
        worksheet: worksheet.to_owned(),
        chart: sheet.dom_id.clone(),
        marks,
        types,
        sets,
    })
}

/// The marks of the last selection step on `worksheet`, when the capture reports none selected
/// there: Tableau can drop a selection once a parameter action has taken it. A step that
/// replaces the selection by one dimension names its marks only when each of the values
/// Tableau matches can be read as one native member.
fn step_marks(
    query: &rfm_ir::app::QueryModule,
    scenario: &ScenarioCapture,
    worksheet: &str,
    types: &mut BTreeMap<String, String>,
) -> Result<Vec<BTreeMap<String, Value>>, String> {
    let none = || format!("{} `{worksheet}`", rfm_ir::oracle::NO_MARK_SELECTED);
    let step = scenario.steps.iter().rev().find_map(|s| match s {
        Step::SelectMarks {
            worksheet: w,
            field,
            values,
            mode,
        } if w == worksheet => Some(Some((field, values, *mode))),
        Step::SelectByClick { worksheet: w, .. } if w == worksheet => Some(None),
        _ => None,
    });
    let Some(Some((field, values, mode))) = step else {
        return Err(none());
    };
    if mode != SelectionMode::Replace {
        return Err(format!(
            "{}, and a selection of mode {mode:?} leaves marks the step does not name",
            none()
        ));
    }
    let mut found = query
        .fields
        .iter()
        .filter(|f| f.role == QueryFieldRole::Dimension && f.title == *field);
    let (Some(dimension), None) = (found.next(), found.next()) else {
        return Err(format!(
            "{}, and the step selects by `{field}`, which is not one dimension of the sheet's \
             query",
            none()
        ));
    };
    let kind = match dimension.value_type {
        QueryFieldType::String => "string",
        QueryFieldType::Number => "number",
        QueryFieldType::Date => "date",
    };
    types.insert(dimension.key.clone(), kind.to_owned());
    let mut marks: Vec<BTreeMap<String, Value>> = Vec::new();
    for value in values {
        let value = step_mark_value(dimension, value).map_err(|reason| {
            format!(
                "{}, and the step's values are the text Tableau shows for `{field}`, which \
                 {reason}",
                none()
            )
        })?;
        let mark = BTreeMap::from([(dimension.key.clone(), value)]);
        if !marks.contains(&mark) {
            marks.push(mark);
        }
    }
    if marks.is_empty() {
        return Err(none());
    }
    Ok(marks)
}

fn step_mark_value(dimension: &QueryField, value: &NativeValue) -> Result<Value, &'static str> {
    let aliases = &dimension.aliases;
    match (dimension.value_type, value) {
        (QueryFieldType::String, NativeValue::String(shown)) => {
            if aliases
                .iter()
                .any(|alias| alias.label == *shown && alias.member.is_empty())
                || (*shown == "Null"
                    && aliases
                        .iter()
                        .all(|alias| alias.member != "Null" && !alias.member.is_empty()))
            {
                return Err("names several members");
            }
            let unaliased = aliases
                .iter()
                .all(|alias| alias.member != *shown)
                .then_some(shown.as_str());
            let mut candidates = aliases
                .iter()
                .filter(|alias| alias.label == *shown)
                .map(|alias| alias.member.as_str())
                .chain(unaliased);
            let Some(member) = candidates.next() else {
                return Err("names no member");
            };
            if candidates.any(|candidate| candidate != member) {
                return Err("names several members");
            }
            Ok(Value::String(member.to_owned()))
        }
        (QueryFieldType::Number, NativeValue::Number(_)) if aliases.is_empty() => {
            Ok(mark_value(value))
        }
        (QueryFieldType::Number, NativeValue::String(_)) => Err("is a number given as text"),
        (QueryFieldType::Date, _) => Err("is a date"),
        _ => Err("names no member"),
    }
}

/// A captured value as a mark is matched by: booleans as the app's text (`True`/`False`, as the
/// fixtures and DAX write them), dates as written.
fn mark_value(value: &NativeValue) -> Value {
    match value {
        NativeValue::Null | NativeValue::NonFinite { .. } => Value::Null,
        NativeValue::Boolean(b) => Value::String(if *b { "True" } else { "False" }.to_owned()),
        NativeValue::Number(n) => Value::Number(n.clone()),
        NativeValue::String(s) => Value::String(s.clone()),
        NativeValue::Date { date } => Value::String(date.clone()),
        NativeValue::DateTime { date_time } => Value::String(date_time.clone()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rfm_ir::NodeId;
    use rfm_ir::app::{MemberAlias, QueryModule};
    use rfm_ir::oracle::{EffectiveState, NO_MARK_SELECTED};
    use rfm_ir::semantic::INSTANCE;
    use rfm_ir::workbook::kind::WORKSHEET;
    use serde_json::json;

    fn marks_for_step(
        value_type: QueryFieldType,
        aliases: &[(&str, &str)],
        values: Vec<NativeValue>,
    ) -> Result<Vec<BTreeMap<String, Value>>, String> {
        let query = QueryModule {
            name: "w".into(),
            export: "w".into(),
            sheet: NodeId::root(WORKSHEET, "W"),
            fields: vec![QueryField {
                key: "f".into(),
                instance: NodeId::root(INSTANCE, "F"),
                tableau_id: "[ds].[F]".into(),
                column: "F".into(),
                value_type,
                role: QueryFieldRole::Dimension,
                title: "F".into(),
                tableau_format: None,
                tableau_format_precision: None,
                column_format: None,
                date_bin: None,
                real: false,
                date_time: false,
                aliases: aliases
                    .iter()
                    .map(|&(member, label)| MemberAlias {
                        member: member.into(),
                        label: label.into(),
                    })
                    .collect(),
                automatic_format: false,
            }],
            dax: None,
            module: None,
            remainder: None,
        };
        let scenario = ScenarioCapture {
            id: "s".into(),
            steps: vec![Step::SelectMarks {
                worksheet: "W".into(),
                field: "F".into(),
                values,
                mode: SelectionMode::Replace,
            }],
            failure: None,
            step_effects: Vec::new(),
            state: EffectiveState {
                active_sheet: "W".into(),
                story_point: None,
                parameters: Vec::new(),
                selections: Vec::new(),
                filters: Vec::new(),
                highlights: None,
            },
            sheets: Vec::new(),
            timings: Default::default(),
        };
        step_marks(&query, &scenario, "W", &mut BTreeMap::new())
    }

    fn refusal(reason: &str) -> String {
        format!(
            "{NO_MARK_SELECTED} `W`, and the step's values are the text Tableau shows for \
             `F`, which {reason}"
        )
    }

    #[test]
    fn step_values_map_an_aliased_string_to_its_member() {
        let marks = marks_for_step(
            QueryFieldType::String,
            &[("N", "North"), ("North", "North district")],
            vec![NativeValue::String("North".into())],
        );
        assert_eq!(marks, Ok(vec![BTreeMap::from([("f".into(), json!("N"))])]));
    }

    #[test]
    fn step_values_map_an_aliased_boolean_to_its_member() {
        let marks = marks_for_step(
            QueryFieldType::String,
            &[("True", "False"), ("False", "No")],
            vec![NativeValue::String("False".into())],
        );
        assert_eq!(
            marks,
            Ok(vec![BTreeMap::from([("f".into(), json!("True"))])])
        );
    }

    #[test]
    fn step_values_refuse_an_alias_that_also_names_an_unaliased_member() {
        let marks = marks_for_step(
            QueryFieldType::String,
            &[("N", "North")],
            vec![NativeValue::String("North".into())],
        );
        assert_eq!(marks, Err(refusal("names several members")));
    }

    #[test]
    fn step_values_refuse_an_alias_of_null() {
        let marks = marks_for_step(
            QueryFieldType::String,
            &[("", "N"), ("N", "North")],
            vec![NativeValue::String("N".into())],
        );
        assert_eq!(marks, Err(refusal("names several members")));
    }

    #[test]
    fn step_values_refuse_the_text_null() {
        let marks = marks_for_step(
            QueryFieldType::String,
            &[],
            vec![NativeValue::String("Null".into())],
        );
        assert_eq!(marks, Err(refusal("names several members")));
    }

    #[test]
    fn step_values_keep_the_text_null_when_null_has_an_alias() {
        let marks = marks_for_step(
            QueryFieldType::String,
            &[("", "Unknown")],
            vec![NativeValue::String("Null".into())],
        );
        assert_eq!(
            marks,
            Ok(vec![BTreeMap::from([("f".into(), json!("Null"))])])
        );
    }

    #[test]
    fn step_values_refuse_a_number_given_as_text() {
        let marks = marks_for_step(
            QueryFieldType::Number,
            &[],
            vec![NativeValue::String("12".into())],
        );
        assert_eq!(marks, Err(refusal("is a number given as text")));
    }

    #[test]
    fn step_values_refuse_a_date_dimension() {
        let marks = marks_for_step(
            QueryFieldType::Date,
            &[],
            vec![NativeValue::String("Jan 2, 2025".into())],
        );
        assert_eq!(marks, Err(refusal("is a date")));
    }

    #[test]
    fn step_values_accept_a_number_on_an_unaliased_number_dimension() {
        let marks = marks_for_step(
            QueryFieldType::Number,
            &[],
            vec![NativeValue::Number(12.into())],
        );
        assert_eq!(marks, Ok(vec![BTreeMap::from([("f".into(), json!(12))])]));
    }

    #[test]
    fn step_values_refuse_a_json_boolean_on_a_string_dimension() {
        let marks = marks_for_step(
            QueryFieldType::String,
            &[],
            vec![
                NativeValue::String("True".into()),
                NativeValue::Boolean(false),
            ],
        );
        assert_eq!(marks, Err(refusal("names no member")));
    }

    #[test]
    fn step_values_refuse_a_number_on_an_aliased_number_dimension() {
        let marks = marks_for_step(
            QueryFieldType::Number,
            &[("12", "Dozen")],
            vec![NativeValue::Number(12.into())],
        );
        assert_eq!(marks, Err(refusal("names no member")));
    }

    #[test]
    fn step_values_refuse_null_on_an_unaliased_number_dimension() {
        let marks = marks_for_step(QueryFieldType::Number, &[], vec![NativeValue::Null]);
        assert_eq!(marks, Err(refusal("names no member")));
    }

    #[test]
    fn a_boolean_mark_is_matched_by_the_text_the_app_draws() {
        assert_eq!(
            mark_value(&NativeValue::Boolean(false)),
            Value::String("False".into())
        );
        assert_eq!(
            mark_value(&NativeValue::Boolean(true)),
            Value::String("True".into())
        );
    }
}
