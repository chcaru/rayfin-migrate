use std::collections::{BTreeMap, BTreeSet};

use rfm_ir::data_app::{
    AccessType, Binding, Control, ControlKind, DataAppInput, FormModule, ListSource, OrderTerm,
    SubformSource, WindowKind,
};
use rfm_ir::form_gates::{
    FormCheck, FormCheckAt, FormCounts, FormFinding, FormFindingKind, FormG2Report, FormG4aReport,
    FormG4bReport, FormGateReports, FormNotJudged, FormReadCost, FormWindowCondition,
};
use rfm_ir::gates::{GateOutcome, PixelRect};
use rfm_ir::reference::{ExactValue, ItemReference, RectUnit, RefRect, Scenario};
use serde::Deserialize;
use serde_json::{Value, json};

use super::browser::{BrowserControl, BrowserForm, Read, ReadError, WindowSizes};

mod identity;

pub(super) const TOLERANCE_PX: f64 = 1.0;
const UNSUPPORTED_RICH_TEXT: &str = "unsupportedRichText";

#[derive(Default)]
pub(super) struct Checks {
    text: Vec<FormCheck>,
    binding: Vec<FormCheck>,
    layout: Vec<FormCheck>,
    layout_conditions: Vec<FormWindowCondition>,
    findings: Vec<FormFinding>,
    rich_text_controls: BTreeSet<(String, String)>,
    reads: Vec<FormReadCost>,
    max_edge_error: Option<f64>,
}

fn pair(
    at: &FormCheckAt,
    property: &str,
    expected: Value,
    observed: Option<Value>,
    same: bool,
) -> FormCheck {
    FormCheck {
        at: at.clone(),
        property: property.into(),
        expected: Some(expected),
        observed,
        outcome: if same {
            GateOutcome::Pass
        } else {
            GateOutcome::Fail
        },
        not_judged: None,
    }
}

fn equal(at: &FormCheckAt, property: &str, expected: Value, observed: Option<Value>) -> FormCheck {
    let same = observed.as_ref() == Some(&expected);
    pair(at, property, expected, observed, same)
}

fn text_check(
    at: &FormCheckAt,
    expected: Option<&str>,
    paired: Result<Option<&BrowserControl>, FormNotJudged>,
    not_judged: Option<FormNotJudged>,
    declared_key: bool,
) -> FormCheck {
    if let Err(reason) = paired
        && (reason == FormNotJudged::RecordIdentityUnpaired
            || declared_key && reason == FormNotJudged::RecordIdentityAmbiguous)
    {
        return pair(
            at,
            "text",
            json!("a matching record identity"),
            Some(json!(reason)),
            false,
        );
    }
    if paired
        .ok()
        .flatten()
        .is_some_and(|control| control.value_status.as_deref() == Some(UNSUPPORTED_RICH_TEXT))
    {
        return unsupported_text(at, expected);
    }
    if let Some(reason) = not_judged {
        return unjudged(at, "text", reason);
    }
    let Some(expected) = expected else {
        return equal(at, "text", json!("shown text evidence"), None);
    };
    match paired {
        Ok(observed) => equal(
            at,
            "text",
            json!(expected),
            observed.and_then(|control| control.text.as_ref().map(|text| json!(text))),
        ),
        Err(reason) => unjudged(at, "text", reason),
    }
}

fn unsupported_text(at: &FormCheckAt, expected: Option<&str>) -> FormCheck {
    let mut check = pair(
        at,
        "text",
        json!(expected),
        Some(json!(UNSUPPORTED_RICH_TEXT)),
        false,
    );
    if expected.is_none() {
        check.expected = None;
    }
    check
}

fn unjudged(at: &FormCheckAt, property: &str, reason: FormNotJudged) -> FormCheck {
    FormCheck {
        at: at.clone(),
        property: property.into(),
        expected: None,
        observed: None,
        outcome: GateOutcome::NotEvaluable,
        not_judged: Some(reason),
    }
}

fn reason(text: &str) -> Option<FormNotJudged> {
    Some(match text {
        "engine entity unavailable" | "engineEntityUnavailable" => {
            FormNotJudged::EngineEntityUnavailable
        }
        "set by a slot" | "valueSlot" => FormNotJudged::ValueSlot,
        "datasheetDefault" => FormNotJudged::DatasheetDefault,
        "noRenderedRows" => FormNotJudged::NoRenderedRows,
        "recordIdentityUnavailable" => FormNotJudged::RecordIdentityUnavailable,
        _ => return None,
    })
}

fn item_reason(
    item: &ItemReference,
    scenario: &Scenario,
    control: Option<&Control>,
) -> Result<Option<FormNotJudged>, ()> {
    match (item.not_judged.as_deref(), item.access_error) {
        (None, None) => Ok(None),
        (Some("sourceReaderLimit"), Some(2110 | 2427)) if item.text.is_none() => {
            Ok(Some(FormNotJudged::SourceReaderLimit))
        }
        (Some("sourceReaderLimit"), Some(2185))
            if item.text.is_none()
                && scenario
                    .state
                    .get("RecordCount")
                    .is_some_and(|count| count == "0")
                && matches!(control.and_then(binding), Some(Binding::Expression { text, .. })
                    if text.starts_with('=') && item.properties.get("ControlSource") == Some(text)) =>
        {
            Ok(Some(FormNotJudged::SourceReaderLimit))
        }
        (Some(text), None) => reason(text).map(Some).ok_or(()),
        _ => Err(()),
    }
}

fn recorded_limit(at: &FormCheckAt, property: &str, reason: Option<FormNotJudged>) -> FormCheck {
    match reason {
        Some(reason) => unjudged(at, property, reason),
        None => equal(
            at,
            property,
            json!("a known not-judged reason"),
            Some(json!("unrecognizedReason")),
        ),
    }
}

fn item_limit(
    at: &FormCheckAt,
    property: &str,
    item: &ItemReference,
    reason: Option<FormNotJudged>,
) -> FormCheck {
    let mut check = recorded_limit(at, property, reason);
    if reason.is_none()
        && let Some(error) = item.access_error
    {
        check.observed = Some(json!({ "reason": "unrecognizedReason", "accessError": error }));
    }
    check
}

fn location(page: &str, scenario: &Scenario, item: Option<&ItemReference>) -> FormCheckAt {
    FormCheckAt {
        page: page.into(),
        scenario: scenario.id.clone(),
        item: item.map(|value| value.item.clone()),
        record: item.and_then(|value| value.record),
    }
}

fn px(rect: RefRect) -> Option<PixelRect> {
    let scale = if rect.unit == RectUnit::Twips {
        15.0
    } else {
        1.0
    };
    let length = |value| Some(f64::from(i32::try_from(value).ok()?) / scale);
    Some(PixelRect {
        x: length(rect.left)?,
        y: length(rect.top)?,
        width: length(rect.width)?,
        height: length(rect.height)?,
    })
}

fn edge_error(a: PixelRect, b: PixelRect) -> f64 {
    [
        a.x - b.x,
        a.y - b.y,
        a.x + a.width - b.x - b.width,
        a.y + a.height - b.y - b.height,
    ]
    .into_iter()
    .map(f64::abs)
    .fold(0.0, f64::max)
}

fn flags(form: &BrowserForm, property: &str) -> Option<Value> {
    Some(match property {
        "DefaultView" | "CurrentView" => json!(match (property, form.view.as_str()) {
            ("DefaultView", "single") => "0",
            (_, "datasheet") => "2",
            (_, "continuous" | "single") => "1",
            (_, other) => other,
        }),
        "AllowEdits" => truth(form.permissions.edits),
        "AllowAdditions" => truth(form.permissions.additions),
        "AllowDeletions" => truth(form.permissions.deletions),
        "DataEntry" => truth(form.permissions.data_entry),
        "PopUp" => truth(form.window != WindowKind::Page),
        "Modal" => truth(matches!(
            form.window,
            WindowKind::Modal | WindowKind::Dialog
        )),
        "NavigationButtons" => truth(form.navigation_buttons),
        "RecordSelectors" => truth(form.record_selectors),
        "RecordCount" => json!(form.count.to_string()),
        "Recordset.Updatable" => truth(form.updatable),
        _ => return None,
    })
}

fn truth(value: bool) -> Value {
    json!(if value { "True" } else { "False" })
}

fn binding(control: &Control) -> Option<&Binding> {
    match &control.kind {
        ControlKind::TextBox { binding, .. }
        | ControlKind::ComboBox { binding, .. }
        | ControlKind::OptionGroup { binding, .. } => Some(binding),
        _ => None,
    }
}

fn control_source(control: &Control, observed: &BrowserControl) -> Option<Value> {
    let value = match binding(control)? {
        Binding::Unbound => observed.field.as_deref().unwrap_or(""),
        Binding::Field { .. } => observed.field.as_deref()?,
        Binding::Expression { text, .. } => observed.field.as_ref().unwrap_or(text),
    };
    Some(json!(value))
}

fn named_source(expected: &str, observed: &str) -> bool {
    let text = expected
        .strip_prefix('[')
        .and_then(|value| value.strip_suffix(']'))
        .unwrap_or(expected);
    text.eq_ignore_ascii_case(observed)
}

fn sql_text(text: &str) -> &str {
    let text = text.trim_end();
    text.strip_suffix(';').map_or(text, str::trim_end)
}

fn row_source(
    input: &DataAppInput,
    page: &str,
    control: &Control,
    observed: &BrowserControl,
    expected: &str,
) -> (Option<Value>, bool) {
    let ControlKind::ComboBox { list, .. } = &control.kind else {
        return (None, false);
    };
    let Some(list) = input.lists.iter().find(|candidate| &candidate.id == list) else {
        return (None, false);
    };
    let statement = expected
        .split_ascii_whitespace()
        .next()
        .is_some_and(|word| word.eq_ignore_ascii_case("select"));
    match &list.source {
        ListSource::Entity { entity, .. } => {
            let Some(source) = input
                .entities
                .iter()
                .find(|candidate| &candidate.id == entity)
            else {
                return (
                    observed.list_entity.as_ref().map(|value| json!(value)),
                    false,
                );
            };
            let matches_list = observed.list.as_ref() == Some(&list.id)
                && observed.list_entity.as_ref() == Some(entity);
            if statement || source.source.kind() == "rowsource" {
                let name = format!("{page}.{}", control.name);
                let same = matches_list
                    && statement
                    && entity.as_str() == source.source.as_str()
                    && source.source.kind() == "rowsource"
                    && source.source.segments().eq(std::iter::once(name.as_str()))
                    && source
                        .source_text
                        .as_deref()
                        .is_some_and(|text| sql_text(text) == sql_text(expected));
                return (
                    observed.list_entity.as_ref().map(
                        |actual| json!({ "entity": actual, "sourceText": source.source_text }),
                    ),
                    same,
                );
            }
            let same = matches_list
                && entity.as_str() == source.source.as_str()
                && match source.source.kind() {
                    "query" | "table" => source
                        .source
                        .segments()
                        .last()
                        .is_some_and(|name| named_source(expected, &name)),
                    _ => false,
                };
            (
                observed.list_entity.as_ref().map(|value| json!(value)),
                same,
            )
        }
        ListSource::Values { values } => {
            let plain = values.join(";");
            let can_be_plain = values.iter().all(|value| !value.contains([';', '"']));
            let quoted = values
                .iter()
                .map(|value| format!("\"{}\"", value.replace('"', "\"\"")))
                .collect::<Vec<_>>()
                .join(";");
            let same = observed.list.as_ref() == Some(&list.id)
                && observed.list_entity.is_none()
                && (can_be_plain && expected == plain || expected == quoted);
            (Some(json!(plain)), same)
        }
    }
}

fn option_control_source(
    form: Option<&FormModule>,
    binding_checks: &[FormCheck],
    at: &FormCheckAt,
    option: &Control,
    actual: Option<&BrowserControl>,
    expected: &str,
) -> FormCheck {
    let group = form.and_then(|form| {
        form.controls.iter().find(|group| {
            Some(group.index) == option.parent
                && matches!(group.kind, ControlKind::OptionGroup { .. })
        })
    });
    let group_agrees = group
        .and_then(|group| {
            let check_at = |record| {
                binding_checks.iter().find(|check| {
                    check.property == "ControlSource"
                        && check.at.item.as_deref() == Some(group.name.as_str())
                        && check.at.record == record
                })
            };
            check_at(at.record).or_else(|| check_at(None))
        })
        .is_some_and(|check| check.outcome == GateOutcome::Pass);
    let field = actual.and_then(|control| control.field.as_deref());
    let same = actual.is_some_and(|control| {
        control.kind == "optionButton"
            && (field == Some(expected) || (group_agrees && expected.is_empty() && field.is_none()))
    });
    pair(
        at,
        "ControlSource",
        json!(expected),
        field.map(|field| json!(field)),
        same,
    )
}

fn group_value(value: &ExactValue) -> String {
    match value {
        ExactValue::Null => String::new(),
        ExactValue::Number { decimal, .. } => decimal.clone(),
        ExactValue::Text { value } | ExactValue::DateTime { value } => value.clone(),
        ExactValue::Boolean { value } => value.to_string(),
    }
}

fn cell_key(value: &ExactValue) -> (u8, &str) {
    match value {
        ExactValue::Null => (0, ""),
        ExactValue::Boolean { value } => (1, if *value { "1" } else { "0" }),
        ExactValue::Text { value } => (2, value),
        ExactValue::Number { decimal, scale } => {
            let number = if *scale == 0 || !decimal.contains('.') {
                decimal
            } else {
                decimal.trim_end_matches('0').trim_end_matches('.')
            };
            (3, if number == "-0" { "0" } else { number })
        }
        ExactValue::DateTime { value } => (4, value.strip_suffix(".000").unwrap_or(value)),
    }
}

fn list_cell_key(value: &ExactValue) -> (u8, &str) {
    match value {
        ExactValue::Text { value } if value.is_empty() => (0, ""),
        ExactValue::Text { value } if value.bytes().all(|byte| byte.is_ascii_digit()) => (3, value),
        ExactValue::Number { decimal, .. } => (3, decimal),
        ExactValue::DateTime { value } => (4, value),
        other => cell_key(other),
    }
}

fn row_keys(rows: &[Vec<ExactValue>], cell: fn(&ExactValue) -> (u8, &str)) -> Vec<Vec<(u8, &str)>> {
    rows.iter()
        .map(|row| row.iter().map(cell).collect())
        .collect()
}

fn rows_match(
    expected: &[Vec<ExactValue>],
    actual: &[Vec<ExactValue>],
    cell: fn(&ExactValue) -> (u8, &str),
) -> Option<bool> {
    let mut expected = row_keys(expected, cell);
    let mut actual = row_keys(actual, cell);
    if expected == actual {
        return Some(true);
    }
    expected.sort_unstable();
    actual.sort_unstable();
    (expected == actual).then_some(false)
}

fn currency_columns(input: &DataAppInput, control: Option<&Control>) -> Vec<bool> {
    let Some(ControlKind::ComboBox { list, .. }) = control.map(|control| &control.kind) else {
        return Vec::new();
    };
    let Some(list) = input.lists.iter().find(|candidate| &candidate.id == list) else {
        return Vec::new();
    };
    let ListSource::Entity { entity, .. } = &list.source else {
        return Vec::new();
    };
    input
        .entities
        .iter()
        .filter(|candidate| &candidate.id == entity)
        .flat_map(|entity| entity.fields.iter().take(usize::from(list.columns)))
        .map(|field| field.access_type == AccessType::Currency)
        .collect()
}

type Decimal<'a> = (bool, &'a str, &'a str);

fn decimal(text: &str) -> Option<Decimal<'_>> {
    let body = text.strip_prefix('-').unwrap_or(text);
    let (integer, fraction) = match body.split_once('.') {
        Some((_, "")) => return None,
        Some(parts) => parts,
        None => (body, ""),
    };
    if integer.is_empty()
        || !integer
            .bytes()
            .chain(fraction.bytes())
            .all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let integer = integer.trim_start_matches('0');
    let fraction = fraction.trim_end_matches('0');
    Some((
        text.starts_with('-') && !(integer.is_empty() && fraction.is_empty()),
        integer,
        fraction,
    ))
}

fn list_cell_matches(expected: &ExactValue, actual: &ExactValue, currency: bool) -> bool {
    match (expected, actual) {
        (ExactValue::Text { value }, ExactValue::Null) => value.is_empty(),
        (
            ExactValue::Text { value },
            ExactValue::Number {
                decimal: number, ..
            },
        ) => {
            if currency {
                decimal(value).is_some_and(|parsed| Some(parsed) == decimal(number))
            } else {
                !value.is_empty()
                    && value.bytes().all(|byte| byte.is_ascii_digit())
                    && value == number
            }
        }
        (ExactValue::Null, ExactValue::Text { .. })
        | (ExactValue::Number { .. }, ExactValue::Text { .. }) => false,
        _ => list_cell_key(expected) == list_cell_key(actual),
    }
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum ListCellClass<'a> {
    Literal(u8, &'a str),
    Decimal(Decimal<'a>),
}

fn list_row_class<'a>(row: &'a [ExactValue], currency: &[bool]) -> Vec<ListCellClass<'a>> {
    row.iter()
        .enumerate()
        .map(|(index, cell)| {
            if currency.get(index) == Some(&true)
                && let Some(parsed) = match cell {
                    ExactValue::Text { value } => decimal(value),
                    ExactValue::Number {
                        decimal: number, ..
                    } => decimal(number),
                    _ => None,
                }
            {
                return ListCellClass::Decimal(parsed);
            }
            let (kind, value) = list_cell_key(cell);
            ListCellClass::Literal(kind, value)
        })
        .collect()
}

fn list_row_matches(expected: &[ExactValue], actual: &[ExactValue], currency: &[bool]) -> bool {
    expected.len() == actual.len()
        && expected
            .iter()
            .zip(actual)
            .enumerate()
            .all(|(index, (left, right))| {
                list_cell_matches(left, right, currency.get(index) == Some(&true))
            })
}

fn matches_list_group(
    expected: &[&[ExactValue]],
    actual: &[&[ExactValue]],
    currency: &[bool],
) -> bool {
    if expected.len() != actual.len() {
        return false;
    }
    if expected
        .iter()
        .zip(actual)
        .all(|(left, right)| list_row_matches(left, right, currency))
    {
        return true;
    }
    // Text can match an exact number but not differently written text, so pair rows without merging
    // all the spellings into one key.
    let mut left_match: Vec<Option<usize>> = vec![None; expected.len()];
    let mut right_match: Vec<Option<usize>> = vec![None; actual.len()];
    for start in 0..expected.len() {
        let mut pending = vec![start];
        let mut path = vec![None; actual.len()];
        let mut free = None;
        'find: while let Some(left) = pending.pop() {
            for (right, row) in actual.iter().enumerate() {
                if path[right].is_some() || !list_row_matches(expected[left], row, currency) {
                    continue;
                }
                path[right] = Some(left);
                match right_match[right] {
                    Some(next) => pending.push(next),
                    None => {
                        free = Some(right);
                        break 'find;
                    }
                }
            }
        }
        let Some(mut right) = free else {
            return false;
        };
        while let Some(left) = path[right] {
            right_match[right] = Some(left);
            let Some(previous) = left_match[left].replace(right) else {
                break;
            };
            right = previous;
        }
    }
    true
}

fn list_rows_match(
    expected: &[Vec<ExactValue>],
    actual: &[Vec<ExactValue>],
    currency: &[bool],
) -> Option<bool> {
    if expected.len() != actual.len() {
        return None;
    }
    if expected
        .iter()
        .zip(actual)
        .all(|(left, right)| list_row_matches(left, right, currency))
    {
        return Some(true);
    }
    let mut groups = BTreeMap::<_, (Vec<_>, Vec<_>)>::new();
    for row in expected {
        groups
            .entry(list_row_class(row, currency))
            .or_default()
            .0
            .push(row.as_slice());
    }
    for row in actual {
        groups
            .entry(list_row_class(row, currency))
            .or_default()
            .1
            .push(row.as_slice());
    }
    groups
        .values()
        .all(|(left, right)| matches_list_group(left, right, currency))
        .then_some(false)
}

fn child_rows(read: &Read, control: &Control, columns: &[String]) -> Option<Vec<Vec<ExactValue>>> {
    let child = read.child(&control.dom_id)?;
    if child.state.status != "ready" {
        return None;
    }
    child
        .rows
        .values()
        .map(|row| columns.iter().map(|name| row.get(name).cloned()).collect())
        .collect()
}

fn stated_order(form: &FormModule) -> &[OrderTerm] {
    form.record_source
        .as_ref()
        .map_or(&[], |source| source.order.as_slice())
}

fn child_order<'a>(input: &'a DataAppInput, control: &Control) -> &'a [OrderTerm] {
    let ControlKind::Subform {
        source: SubformSource::Linked { form, .. } | SubformSource::Unlinked { form, .. },
    } = &control.kind
    else {
        return &[];
    };
    input
        .forms
        .iter()
        .find(|candidate| &candidate.id == form)
        .map_or(&[], stated_order)
}

fn target_row_order(
    at: &FormCheckAt,
    order: &[OrderTerm],
    positions: &identity::Positions,
) -> Option<FormCheck> {
    if order.is_empty() {
        return None;
    }
    let paired: Vec<_> = positions
        .pairs
        .iter()
        .zip(&positions.reference)
        .filter_map(|(position, row)| position.as_ref().ok().zip(row.as_deref()))
        .collect();
    if paired.len() < 2 {
        return None;
    }
    // The native sequence supplies direction and collation. Give tied tuples the same rank.
    let mut ranks = BTreeMap::new();
    let mut observed = Vec::with_capacity(paired.len());
    for (position, row) in paired {
        let key = order
            .iter()
            .map(|term| {
                let native = row.iter().find(|field| field.field == term.field)?;
                Some(cell_key(&native.value))
            })
            .collect::<Option<Vec<_>>>();
        let Some(key) = key else {
            return Some(unjudged(
                at,
                "rowOrder",
                FormNotJudged::OrderTermNotRecorded,
            ));
        };
        let next = ranks.len() + 1;
        let rank = *ranks.entry(key).or_insert(next);
        observed.push((*position, rank));
    }
    let expected: Vec<_> = observed.iter().map(|(_, rank)| *rank).collect();
    observed.sort_unstable_by_key(|(position, _)| *position);
    let observed: Vec<_> = observed.into_iter().map(|(_, rank)| rank).collect();
    Some(equal(
        at,
        "rowOrder",
        json!(expected),
        Some(json!(observed)),
    ))
}

fn child_order_matches(
    expected: &[Vec<ExactValue>],
    actual: &[Vec<ExactValue>],
    columns: &[String],
    order: &[OrderTerm],
) -> Option<bool> {
    if expected.len() < 2 {
        return Some(true);
    }
    let indices = order
        .iter()
        .map(|term| columns.iter().position(|name| name == &term.field))
        .collect::<Option<Vec<_>>>()?;
    let mut same = true;
    for (left, right) in expected.iter().zip(actual) {
        for &index in &indices {
            same &= cell_key(left.get(index)?) == cell_key(right.get(index)?);
        }
    }
    Some(same)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReferenceColumn {
    name: String,
    order: Option<i32>,
    tab_index: Option<i32>,
    width: Option<i32>,
    hidden: Option<bool>,
}

impl Checks {
    pub(super) fn form_not_recorded(&mut self, form: &FormModule) {
        let at = FormCheckAt {
            page: form
                .source
                .segments()
                .last()
                .map_or_else(|| form.id.clone(), std::borrow::Cow::into_owned),
            scenario: String::new(),
            item: None,
            record: None,
        };
        self.layout.push(equal(
            &at,
            "formNotRecorded",
            json!("a reference page"),
            None,
        ));
    }

    pub(super) fn rich_text_findings(
        &mut self,
        page: &str,
        form: Option<&FormModule>,
        scenario: &Scenario,
    ) {
        let Some(form) = form else { return };
        for control in &form.controls {
            if matches!(&control.kind, ControlKind::TextBox { binding, display, .. }
                if display.rich_text && !matches!(binding, Binding::Unbound))
                && self
                    .rich_text_controls
                    .insert((form.id.clone(), control.dom_id.clone()))
            {
                self.findings.push(FormFinding {
                    at: FormCheckAt {
                        item: Some(control.name.clone()),
                        ..location(page, scenario, None)
                    },
                    reason: FormFindingKind::RichTextFormatting,
                });
            }
        }
    }

    pub(super) fn finish(self) -> FormGateReports {
        FormGateReports {
            g2: FormG2Report {
                counts: FormCounts::of(&self.text),
                checks: self.text,
            },
            g4a: FormG4aReport {
                counts: FormCounts::of(&self.binding),
                checks: self.binding,
                findings: self.findings,
                reads: self.reads,
            },
            g4b: FormG4bReport {
                tolerance_px: TOLERANCE_PX,
                counts: FormCounts::of(&self.layout),
                checks: self.layout,
                conditions: self.layout_conditions,
                max_edge_error_px: self.max_edge_error,
            },
        }
    }

    pub(super) fn not_read(&mut self, page: &str, scenario: &Scenario, why: &str) {
        let reason = reason(why);
        let at = location(page, scenario, None);
        self.binding.push(recorded_limit(&at, "form", reason));
        self.layout.push(recorded_limit(&at, "form", reason));
        if scenario.items.is_empty() {
            self.text.push(recorded_limit(&at, "form", reason));
        }
        for item in &scenario.items {
            let at = location(page, scenario, Some(item));
            let limit = item_reason(item, scenario, None);
            let reason = limit.ok().and_then(|limit| limit.or(reason));
            if limit == Ok(None) && item.text.is_none() {
                self.text
                    .push(equal(&at, "text", json!("shown text evidence"), None));
            } else {
                self.text.push(item_limit(&at, "text", item, reason));
            }
            self.binding.push(item_limit(&at, "control", item, reason));
        }
    }

    pub(super) fn scenario(
        &mut self,
        input: &DataAppInput,
        page: &str,
        form: Option<&FormModule>,
        scenario: &Scenario,
        read: Result<&Read, &ReadError>,
        supplied_sizes: &WindowSizes,
    ) {
        let at = location(page, scenario, None);
        self.layout_conditions
            .extend(
                supplied_sizes
                    .iter()
                    .map(|(form, size)| FormWindowCondition {
                        at: at.clone(),
                        form: form.clone(),
                        width_twips: size.width,
                        height_twips: size.height,
                    }),
            );
        if let Err(error @ ReadError::MissingProbeDriver { .. }) = read {
            let failure = equal(&at, "render", json!("ready"), Some(error.observation()));
            self.text.push(failure.clone());
            self.binding.push(failure.clone());
            self.layout.push(failure);
            return;
        }
        let observed = read.ok().map(|read| &read.target.state);
        let status = read.err().map_or_else(
            || {
                json!(
                    observed
                        .and_then(|state| state.error.as_deref())
                        .unwrap_or("ready")
                )
            },
            ReadError::observation,
        );
        self.layout
            .push(equal(&at, "render", json!("ready"), Some(status)));
        if let Ok(read) = read {
            self.reads.push(FormReadCost {
                at: at.clone(),
                pages: read.target.pages,
            });
        }
        for (property, expected) in &scenario.state {
            if let Some(limit) = expected.strip_prefix("notJudged:") {
                self.binding
                    .push(recorded_limit(&at, property, reason(limit.trim())));
                continue;
            }
            if matches!(
                property.as_str(),
                "DataMode"
                    | "WindowMode"
                    | "InsideWidth"
                    | "InsideHeight"
                    | "DatasheetColumns"
                    | "RowHeight"
                    | "RecordKeys"
            ) {
                continue;
            }
            let actual = observed.and_then(|form| flags(form, property));
            if property == "Recordset.Updatable"
                && expected == "True"
                && actual == Some(json!("False"))
                && form.is_some_and(|input| {
                    input
                        .record_source
                        .as_ref()
                        .is_none_or(|source| source.write.is_none())
                })
            {
                self.findings.push(FormFinding {
                    at: at.clone(),
                    reason: FormFindingKind::UpdatabilityLoss,
                });
            } else {
                self.binding
                    .push(equal(&at, property, json!(expected), actual));
            }
        }
        if let Some(expected) = scenario.window
            && !form.is_some_and(|form| supplied_sizes.contains_key(&form.id))
        {
            let size = observed.map(|form| PixelRect {
                x: 0.0,
                y: 0.0,
                width: form.size.width,
                height: form.size.height,
            });
            self.recorded_rectangle(&at, "insideSize", expected, size);
        }
        let datasheet = scenario
            .state
            .get("CurrentView")
            .is_some_and(|view| view == "2");
        if datasheet {
            self.datasheet(&at, scenario, form, read.ok());
        }
        let first_binding = self.binding.len();
        let mut option_sources = Vec::new();
        let key = identity::declared_key(input, form);
        let positions = identity::positions(key, scenario, read.ok().map(|read| &read.target));
        if let Err(issue) = positions {
            self.text.push(equal(
                &at,
                "recordKeys",
                json!("record identity evidence"),
                Some(json!(issue)),
            ));
        }
        if let (Some(form), Ok(positions)) = (form, &positions)
            && let Some(check) = target_row_order(&at, stated_order(form), positions)
        {
            self.binding.push(check);
        }
        let mut unsupported: BTreeSet<_> = read
            .ok()
            .into_iter()
            .flat_map(|read| read.target.controls.values())
            .filter(|control| control.value_status.as_deref() == Some(UNSUPPORTED_RICH_TEXT))
            .map(|control| (control.id.as_str(), control.record))
            .collect();
        for item in &scenario.items {
            let at = location(page, scenario, Some(item));
            let control = form.and_then(|form| {
                form.controls
                    .iter()
                    .find(|control| control.name == item.item)
            });
            let raw = read.ok().and_then(|read| {
                let id = &control?.dom_id;
                let record = item.record.and_then(|record| record.checked_add(1));
                read.target.controls.get(&(id.clone(), record))
            });
            let from_reference = item_reason(item, scenario, control);
            let unjudged_by = from_reference.ok().flatten().or_else(|| {
                (item.text.is_some()
                    && input.slots.iter().any(|slot| {
                        slot.event == "Value"
                            && form.is_some_and(|form| slot.form == form.id)
                            && slot.control.as_ref() == Some(&item.item)
                    }))
                .then_some(FormNotJudged::InputValueSlot)
            });
            let paired = match (item.record, positions.as_ref()) {
                (None, _) => Ok(raw),
                (Some(_), Err(_)) => Ok(None),
                (Some(_), _) if read.is_err() => Ok(None),
                (Some(record), Ok(positions)) => positions
                    .pairs
                    .get(usize::try_from(record).unwrap_or(usize::MAX))
                    .copied()
                    .unwrap_or(Err(FormNotJudged::RecordIdentityUnavailable))
                    .map(|position| {
                        let id = &control?.dom_id;
                        read.ok()?
                            .target
                            .controls
                            .get(&(id.clone(), Some(position)))
                    }),
            };
            if from_reference.is_err() {
                self.text.push(item_limit(&at, "text", item, None));
                self.binding.push(item_limit(&at, "control", item, None));
            } else {
                if let Ok(Some(observed)) = paired {
                    unsupported.remove(&(observed.id.as_str(), observed.record));
                }
                self.text.push(text_check(
                    &at,
                    item.text.as_deref(),
                    paired,
                    unjudged_by,
                    !key.is_empty(),
                ));
            }
            let property_observation = if item.record.is_some() && positions.is_err() {
                Err(FormNotJudged::RecordIdentityUnavailable)
            } else {
                paired
            };
            if let Some(control) =
                control.filter(|control| matches!(control.kind, ControlKind::OptionButton { .. }))
                && let Some(expected) = item.properties.get("ControlSource")
            {
                option_sources.push((
                    at.clone(),
                    control,
                    property_observation.ok().flatten(),
                    expected,
                ));
            }
            self.control(input, &at, item, control, property_observation, read.ok());
            if datasheet {
                continue;
            }
            if unjudged_by == Some(FormNotJudged::EngineEntityUnavailable) {
                self.layout.push(unjudged(
                    &at,
                    "rect",
                    FormNotJudged::EngineEntityUnavailable,
                ));
            } else if let Some(expected) = item.rect {
                self.recorded_rectangle(
                    &at,
                    "rect",
                    expected,
                    raw.and_then(|control| control.rect),
                );
            }
        }
        for (id, record) in unsupported {
            let item = form
                .and_then(|form| form.controls.iter().find(|control| control.dom_id == id))
                .map_or(id, |control| &control.name);
            let at = FormCheckAt {
                item: Some(item.to_owned()),
                record: record.and_then(|position| position.checked_sub(1)),
                ..location(page, scenario, None)
            };
            self.text.push(unsupported_text(&at, None));
        }
        for (at, option, actual, expected) in option_sources {
            self.binding.push(option_control_source(
                form,
                &self.binding[first_binding..],
                &at,
                option,
                actual,
                expected,
            ));
        }
    }

    fn datasheet(
        &mut self,
        at: &FormCheckAt,
        scenario: &Scenario,
        form: Option<&FormModule>,
        read: Option<&Read>,
    ) {
        let columns = scenario.state.get("DatasheetColumns");
        let sheet = read.and_then(|read| read.target.state.datasheet.as_ref());
        match columns.map(|value| serde_json::from_str::<Vec<ReferenceColumn>>(value)) {
            Some(Ok(mut columns)) => {
                columns.sort_by_key(|column| {
                    (
                        column.order.filter(|order| *order > 0).unwrap_or(i32::MAX),
                        column.tab_index.unwrap_or(i32::MAX),
                    )
                });
                let mut visible_count = 0;
                for column in columns {
                    let at = FormCheckAt {
                        item: Some(column.name.clone()),
                        ..at.clone()
                    };
                    let control = form.and_then(|form| {
                        form.controls
                            .iter()
                            .find(|control| control.name == column.name)
                    });
                    let actual = control.and_then(|control| {
                        sheet?
                            .columns
                            .iter()
                            .enumerate()
                            .find(|(_, column)| column.id == control.dom_id)
                    });
                    let hidden = control.and_then(|control| {
                        let read = read?;
                        sheet?;
                        let has_cell = read
                            .target
                            .controls
                            .values()
                            .any(|cell| cell.id == control.dom_id);
                        Some(actual.is_none() && !has_cell)
                    });
                    if !column.order.is_some_and(|order| order > 0) && column.tab_index.is_none() {
                        self.layout.push(equal(
                            &at,
                            "datasheetColumns",
                            json!("written order or tab index"),
                            None,
                        ));
                    }
                    if let Some(expected) = column.hidden {
                        self.layout.push(equal(
                            &at,
                            "columnHidden",
                            json!(expected),
                            hidden.map(|hidden| json!(hidden)),
                        ));
                    } else {
                        self.layout.push(equal(
                            &at,
                            "columnHidden",
                            json!("column visibility"),
                            None,
                        ));
                    }
                    if column.hidden == Some(false) {
                        self.layout.push(equal(
                            &at,
                            "columnOrder",
                            json!(visible_count),
                            actual.map(|(index, _)| json!(index)),
                        ));
                        visible_count += 1;
                    }
                    match column.width {
                        Some(-1) => self.layout.push(unjudged(
                            &at,
                            "columnWidth",
                            FormNotJudged::DatasheetDefault,
                        )),
                        Some(width) if column.hidden == Some(false) => {
                            self.length(
                                &at,
                                "columnWidth",
                                f64::from(width) / 15.0,
                                actual.map(|(_, column)| column.width),
                            );
                        }
                        None => {
                            self.layout
                                .push(equal(&at, "columnWidth", json!("column width"), None))
                        }
                        _ => {}
                    }
                }
                self.layout.push(equal(
                    at,
                    "visibleColumnCount",
                    json!(visible_count),
                    sheet.map(|sheet| json!(sheet.columns.len())),
                ));
            }
            Some(Err(_)) | None => self.layout.push(equal(
                at,
                "datasheetColumns",
                json!("column observations"),
                None,
            )),
        }
        match scenario
            .state
            .get("RowHeight")
            .map(|value| value.parse::<i32>())
        {
            Some(Ok(-1)) => {
                self.layout
                    .push(unjudged(at, "rowHeight", FormNotJudged::DatasheetDefault))
            }
            Some(Ok(height)) => {
                let mut rows = read
                    .into_iter()
                    .flat_map(|read| &read.target.row_heights)
                    .peekable();
                if rows.peek().is_none() {
                    if sheet.is_some() && read.is_some_and(|read| read.target.state.count == 0) {
                        self.layout
                            .push(unjudged(at, "rowHeight", FormNotJudged::NoRenderedRows));
                    } else {
                        self.length(at, "rowHeight", f64::from(height) / 15.0, None);
                    }
                }
                for (record, measured) in rows {
                    let at = FormCheckAt {
                        record: record.checked_sub(1),
                        ..at.clone()
                    };
                    self.length(&at, "rowHeight", f64::from(height) / 15.0, Some(*measured));
                }
            }
            Some(Err(_)) | None => {
                self.layout
                    .push(equal(at, "rowHeight", json!("a height in twips"), None))
            }
        }
    }

    fn recorded_rectangle(
        &mut self,
        at: &FormCheckAt,
        property: &str,
        expected: RefRect,
        actual: Option<PixelRect>,
    ) {
        if let Some(rect) = px(expected) {
            self.rectangle(at, property, rect, actual);
        } else {
            self.layout.push(equal(
                at,
                property,
                json!("a rectangle with supported coordinates"),
                None,
            ));
        }
    }

    fn length(&mut self, at: &FormCheckAt, property: &str, expected: f64, actual: Option<f64>) {
        self.layout.push(pair(
            at,
            property,
            json!(expected),
            actual.map(|value| json!(value)),
            actual.is_some_and(|value| (expected - value).abs() <= TOLERANCE_PX),
        ));
    }

    fn rectangle(
        &mut self,
        at: &FormCheckAt,
        property: &str,
        expected: PixelRect,
        actual: Option<PixelRect>,
    ) {
        let error = actual.map(|actual| edge_error(expected, actual));
        if let Some(error) = error {
            self.max_edge_error = Some(
                self.max_edge_error
                    .map_or(error, |largest| largest.max(error)),
            );
        }
        self.layout.push(pair(
            at,
            property,
            json!(expected),
            actual.map(|value| json!(value)),
            error.is_some_and(|error| error <= TOLERANCE_PX),
        ));
    }

    fn control(
        &mut self,
        input: &DataAppInput,
        at: &FormCheckAt,
        item: &ItemReference,
        control: Option<&Control>,
        observation: Result<Option<&BrowserControl>, FormNotJudged>,
        read: Option<&Read>,
    ) {
        let hidden_without_element = matches!(observation, Ok(None))
            && control.is_some()
            && read.is_some_and(|read| read.target.state.status == "ready")
            && item.state.map_or_else(
                || {
                    item.properties
                        .get("Visible")
                        .is_some_and(|value| value == "False")
                },
                |state| !state.visible,
            );
        let actual = observation.ok().flatten();
        if let Some(expected) = item.state {
            for (property, expected, value) in [
                (
                    "visible",
                    expected.visible,
                    actual.map(|control| control.visible),
                ),
                (
                    "enabled",
                    expected.enabled,
                    actual.map(|control| control.enabled),
                ),
                (
                    "locked",
                    expected.locked,
                    actual.map(|control| control.locked),
                ),
            ] {
                let check = if hidden_without_element && property != "visible" {
                    unjudged(at, property, FormNotJudged::HiddenControl)
                } else {
                    let value = value.or_else(|| hidden_without_element.then_some(false));
                    equal(
                        at,
                        property,
                        json!(expected),
                        value.map(|value| json!(value)),
                    )
                };
                self.binding.push(check);
            }
        }
        for (property, expected) in &item.properties {
            let value = match property.as_str() {
                "ControlSource"
                    if control.is_some_and(|control| {
                        matches!(control.kind, ControlKind::OptionButton { .. })
                    }) =>
                {
                    continue;
                }
                "ControlSource" => control
                    .zip(actual)
                    .and_then(|(input, actual)| control_source(input, actual)),
                "RowSource" => {
                    let (value, same) = control
                        .zip(actual)
                        .map_or((None, false), |(control, actual)| {
                            row_source(input, &at.page, control, actual, expected)
                        });
                    self.binding
                        .push(pair(at, property, json!(expected), value, same));
                    continue;
                }
                "BoundColumn" => actual
                    .and_then(|value| value.bound_column)
                    .map(|value| json!(value.to_string())),
                "ColumnCount" => actual
                    .and_then(|value| value.column_count)
                    .map(|value| json!(value.to_string())),
                "TabStop" => actual.and_then(|value| value.tab_stop).map(truth),
                "LimitToList" => actual.and_then(|value| value.limit_to_list).map(truth),
                "DecimalPlaces" => {
                    actual.map(|value| json!(value.decimals.unwrap_or(255).to_string()))
                }
                "LinkMasterFields" => {
                    actual.map(|value| json!(value.link_master.as_deref().unwrap_or("")))
                }
                "LinkChildFields" => {
                    actual.map(|value| json!(value.link_child.as_deref().unwrap_or("")))
                }
                "OptionValue" => actual
                    .and_then(|value| value.option_value.as_ref())
                    .map(|value| json!(value)),
                "Visible" if item.state.is_none() => actual
                    .map(|value| truth(value.visible))
                    .or_else(|| hidden_without_element.then(|| truth(false))),
                "Enabled" if item.state.is_none() => actual.map(|value| truth(value.enabled)),
                "Locked" if item.state.is_none() => actual.map(|value| truth(value.locked)),
                "Visible" | "Enabled" | "Locked" => continue, // Checked from structured state.
                "Caption" => continue, // Label and button captions are checked as shown text.
                "Format" => continue,  // G2 compares displayed text, not the format string.
                "ListCount" => continue, // The compared list rows account for their count.
                "Columns" => continue, // Names the row fields selected in child_rows.
                "RecordCount" => continue, // Compared as child row cardinality below.
                _ => {
                    self.binding.push(pair(
                        at,
                        property,
                        json!(expected),
                        Some(json!("unknownRecordedProperty")),
                        false,
                    ));
                    continue;
                }
            };
            let check = if hidden_without_element
                && matches!(
                    property.as_str(),
                    "Enabled" | "Locked" | "TabStop" | "ControlSource" | "DecimalPlaces"
                ) {
                unjudged(at, property, FormNotJudged::HiddenControl)
            } else {
                equal(at, property, json!(expected), value)
            };
            self.binding.push(check);
        }
        if let Some(value) = item.value.as_ref().filter(|_| {
            control.is_some_and(|control| matches!(control.kind, ControlKind::OptionGroup { .. }))
        }) {
            let value = group_value(value);
            let actual = actual
                .filter(|control| control.kind == "optionGroup")
                .map(|control| json!(control.value.as_deref().unwrap_or("")));
            self.binding
                .push(equal(at, "checkedValue", json!(value), actual));
        }
        if let Some(expected) = &item.rows {
            let child =
                control.filter(|control| matches!(control.kind, ControlKind::Subform { .. }));
            let columns = child
                .and_then(|_| item.properties.get("Columns"))
                .and_then(|columns| serde_json::from_str::<Vec<String>>(columns).ok());
            let actual = if let Some(child) = child {
                read.zip(columns.as_deref())
                    .and_then(|(read, columns)| child_rows(read, child, columns))
            } else {
                actual.and_then(|control| control.rows.clone())
            };
            let cardinality_matches = if let Some(child) = child {
                let count = match item.properties.get("RecordCount") {
                    Some(count) => count.parse().ok(),
                    None => u32::try_from(expected.len()).ok(),
                };
                read.and_then(|read| read.child(&child.dom_id))
                    .is_some_and(|form| count == Some(form.state.count))
            } else {
                true
            };
            let matched = actual
                .as_ref()
                .filter(|_| cardinality_matches)
                .and_then(|rows| {
                    if child.is_some() {
                        rows_match(expected, rows, cell_key)
                    } else {
                        list_rows_match(expected, rows, &currency_columns(input, control))
                    }
                });
            let order = child.map_or(&[][..], |control| child_order(input, control));
            let same =
                match matched {
                    None => false,
                    Some(_) if !order.is_empty() => {
                        let Some(same) = actual.as_ref().zip(columns.as_deref()).and_then(
                            |(actual, columns)| {
                                child_order_matches(expected, actual, columns, order)
                            },
                        ) else {
                            self.binding.push(unjudged(
                                at,
                                "rows",
                                FormNotJudged::OrderTermNotRecorded,
                            ));
                            return;
                        };
                        same
                    }
                    Some(in_order) => {
                        if !in_order {
                            self.findings.push(FormFinding {
                                at: at.clone(),
                                reason: FormFindingKind::RowOrder,
                            });
                        }
                        true
                    }
                };
            self.binding.push(pair(
                at,
                "rows",
                json!(expected),
                actual.map(|rows| json!(rows)),
                same,
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn observed_control(id: &str, kind: &str) -> BrowserControl {
        serde_json::from_value(json!({
            "id": id,
            "kind": kind,
            "visible": true,
            "enabled": true,
            "locked": false
        }))
        .unwrap()
    }

    fn observed_form(id: &str, overrides: Value) -> BrowserForm {
        let mut observed = json!({
            "id": id, "view": "single", "window": "page", "position": 0, "count": 0,
            "size": {"width": 200.0, "height": 100.0}, "status": "ready", "controls": [],
            "permissions": {"edits": false, "additions": false, "deletions": false},
            "updatable": false, "navigationButtons": false, "recordSelectors": false,
            "pagesRead": 0, "records": {"first": 0, "rows": []},
        });
        observed
            .as_object_mut()
            .unwrap()
            .extend(overrides.as_object().unwrap().clone());
        serde_json::from_value(observed).unwrap()
    }

    fn repeated_text_check(declared: bool, records: &[&str]) -> FormCheck {
        let mut input: DataAppInput = serde_json::from_str(include_str!(
            "../../../../access/tests/expected/forms_f1.json"
        ))
        .unwrap();
        let read_entity = super::super::browser::module(&input, "F1")
            .unwrap()
            .record_source
            .as_ref()
            .unwrap()
            .read
            .clone();
        input
            .entities
            .iter_mut()
            .find(|entity| entity.id == read_entity)
            .unwrap()
            .key = if declared {
            vec!["Id".into()]
        } else {
            Vec::new()
        };
        let form = super::super::browser::module(&input, "F1").unwrap();
        let control = &form.controls[0];
        let number = |decimal: &str| json!({"kind": "number", "decimal": decimal, "scale": 0});
        let reference = json!([[{"field": "Id", "value": number("1")}]]).to_string();
        let scenario: Scenario = serde_json::from_value(json!({
            "id": "example", "steps": [], "tables": [], "state": {"RecordKeys": reference},
            "items": [{"item": control.name, "record": 0, "text": "shown", "properties": {}}]
        }))
        .unwrap();
        let rows: Vec<_> = records
            .iter()
            .map(|record| json!({"Id": number(record)}))
            .collect();
        let target = observed_form(
            &form.id,
            json!({"count": rows.len(), "records": {"first": 0, "rows": rows}}),
        );
        let read = super::super::browser::observed_read(target, Vec::new());
        let mut checks = Checks::default();
        checks.scenario(
            &input,
            "F1",
            Some(form),
            &scenario,
            Ok(&read),
            &WindowSizes::new(),
        );
        checks.finish().g2.checks.into_iter().next().unwrap()
    }

    #[test]
    fn an_unpaired_record_is_a_failure_even_without_a_declared_key() {
        let check = repeated_text_check(false, &["2"]);
        assert_eq!(
            check.outcome,
            GateOutcome::Fail,
            "unpaired records are failures"
        );
        assert_eq!(check.not_judged, None);
        assert_eq!(check.observed, Some(json!("recordIdentityUnpaired")));
    }

    #[test]
    fn an_ambiguous_declared_record_key_is_a_failure() {
        let check = repeated_text_check(true, &["1", "1"]);
        assert_eq!(
            check.outcome,
            GateOutcome::Fail,
            "ambiguity on a declared key is a failure"
        );
        assert_eq!(check.not_judged, None);
        assert_eq!(check.observed, Some(json!("recordIdentityAmbiguous")));
    }

    #[test]
    fn an_ambiguous_record_without_a_declared_key_is_not_judged() {
        let check = repeated_text_check(false, &["1", "1"]);
        assert_eq!(check.outcome, GateOutcome::NotEvaluable);
        assert_eq!(
            check.not_judged,
            Some(FormNotJudged::RecordIdentityAmbiguous)
        );
    }

    #[test]
    fn repeated_control_properties_follow_the_paired_record() {
        let mut input: DataAppInput = serde_json::from_str(include_str!(
            "../../../../access/tests/expected/forms_f1.json"
        ))
        .unwrap();
        let read_entity = input.forms[0].record_source.as_ref().unwrap().read.clone();
        input
            .entities
            .iter_mut()
            .find(|entity| entity.id == read_entity)
            .unwrap()
            .key = vec!["Id".into()];
        let form = super::super::browser::module(&input, "F1").unwrap();
        let control = form
            .controls
            .iter()
            .find(|control| matches!(control.kind, ControlKind::TextBox { .. }))
            .unwrap();
        let number = |decimal: &str| json!({"kind": "number", "decimal": decimal, "scale": 0});
        let keys = ["1", "2"].map(|id| [json!({"field": "Id", "value": number(id)})]);
        let scenario: Scenario = serde_json::from_value(json!({
            "id": "example", "steps": [], "tables": [], "state": {"RecordKeys": json!(keys).to_string()},
            "items": [
                {"item": control.name, "record": 0, "text": "shown", "properties": {},
                    "state": {"visible": true, "enabled": false, "locked": false}},
                {"item": control.name, "record": 1, "properties": {},
                    "state": {"visible": false, "enabled": true, "locked": false}}
            ]
        }))
        .unwrap();
        let target = observed_form(
            &form.id,
            json!({
                "count": 2, "records": {"first": 0, "rows": [ {"Id": number("2")}, {"Id": number("1")} ]},
                "controls": [{"id": control.dom_id, "kind": "textBox", "record": 2, "text": "shown",
                    "visible": true, "enabled": false, "locked": false}]
            }),
        );
        let read = super::super::browser::observed_read(target, Vec::new());
        let mut checks = Checks::default();
        checks.scenario(
            &input,
            "F1",
            Some(form),
            &scenario,
            Ok(&read),
            &WindowSizes::new(),
        );
        let report = checks.finish().g4a;
        let check = |record, property| {
            report
                .checks
                .iter()
                .find(|check| check.at.record == Some(record) && check.property == property)
                .unwrap()
        };
        assert_eq!(check(0, "enabled").outcome, GateOutcome::Pass);
        assert_eq!(check(1, "visible").outcome, GateOutcome::Pass);
        assert_eq!(
            check(1, "enabled").not_judged,
            Some(FormNotJudged::HiddenControl)
        );
    }

    #[test]
    fn an_exempted_items_visibility_still_fails_the_binding_gate() {
        let input: DataAppInput = serde_json::from_str(include_str!(
            "../../../../access/tests/expected/forms_f1.json"
        ))
        .unwrap();
        let form = super::super::browser::module(&input, "F1").unwrap();
        let control = &form.controls[0];
        let scenario: Scenario = serde_json::from_value(json!({
            "id": "example", "steps": [], "tables": [], "state": {},
            "items": [{"item": control.name, "notJudged": "valueSlot", "properties": {},
                "state": {"visible": false, "enabled": true, "locked": false}}]
        }))
        .unwrap();
        let target = observed_form(
            &form.id,
            json!({"controls": [{"id": control.dom_id, "kind": "textBox", "visible": true,
                "enabled": true, "locked": false}]}),
        );
        let read = super::super::browser::observed_read(target, Vec::new());
        let mut checks = Checks::default();
        checks.scenario(
            &input,
            "F1",
            Some(form),
            &scenario,
            Ok(&read),
            &WindowSizes::new(),
        );
        let report = checks.finish();
        assert_eq!(
            report.g2.counts.reasons.get(&FormNotJudged::ValueSlot),
            Some(&1)
        );
        assert!(
            report
                .g4a
                .checks
                .iter()
                .any(|check| check.property == "visible" && check.outcome == GateOutcome::Fail),
            "the text exemption must not hide a visibility difference",
        );
    }

    #[test]
    fn unsupported_recorded_properties_fail_and_named_exceptions_do_not() {
        let input: DataAppInput = serde_json::from_str(include_str!(
            "../../../../access/tests/expected/forms_f1.json"
        ))
        .unwrap();
        let control = &input.forms[0].controls[0];
        let actual = observed_control(&control.dom_id, "textBox");
        let item: ItemReference = serde_json::from_value(json!({
            "item": control.name,
            "properties": {
                "Caption": "one", "Format": "two", "ListCount": "3",
                "Unknown": "unknownRecordedProperty"
            }
        }))
        .unwrap();
        let at = FormCheckAt {
            page: "F1".into(),
            scenario: "example".into(),
            item: Some(control.name.clone()),
            record: None,
        };
        let mut checks = Checks::default();
        checks.control(&input, &at, &item, Some(control), Ok(Some(&actual)), None);
        let [check] = checks.binding.as_slice() else {
            panic!("only the unknown recorded property must produce a check");
        };
        assert_eq!(check.property, "Unknown");
        assert_eq!(check.outcome, GateOutcome::Fail);
        assert_eq!(check.observed, Some(json!("unknownRecordedProperty")));
    }

    #[test]
    fn control_state_prefers_the_structured_copy_and_checks_raw_fallbacks() {
        let input: DataAppInput = serde_json::from_str(include_str!(
            "../../../../access/tests/expected/forms_f1.json"
        ))
        .unwrap();
        let control = &input.forms[0].controls[0];
        let actual = observed_control(&control.dom_id, "textBox");
        let at = FormCheckAt {
            page: "F1".into(),
            scenario: "example".into(),
            item: Some(control.name.clone()),
            record: None,
        };
        let mut item: ItemReference = serde_json::from_value(json!({
            "item": control.name,
            "properties": {"Visible": "False", "Enabled": "False", "Locked": "True"}
        }))
        .unwrap();
        let mut checks = Checks::default();
        checks.control(&input, &at, &item, Some(control), Ok(Some(&actual)), None);
        let failed: Vec<_> = checks
            .binding
            .iter()
            .filter(|check| check.outcome == GateOutcome::Fail)
            .map(|check| check.property.as_str())
            .collect();
        assert_eq!(failed, ["Enabled", "Locked", "Visible"]);

        item.state = Some(rfm_ir::reference::ItemState {
            visible: true,
            enabled: true,
            locked: false,
        });
        let mut checks = Checks::default();
        checks.control(&input, &at, &item, Some(control), Ok(Some(&actual)), None);
        assert_eq!(FormCounts::of(&checks.binding).fail, 0);
        assert_eq!(FormCounts::of(&checks.binding).pass, 3);
    }

    #[test]
    fn an_absent_control_passes_only_its_confirmed_hidden_state() {
        let input: DataAppInput = serde_json::from_str(include_str!(
            "../../../../access/tests/expected/forms_f1.json"
        ))
        .unwrap();
        let form = &input.forms[0];
        let control = form
            .controls
            .iter()
            .find(|control| matches!(control.kind, ControlKind::TextBox { .. }))
            .unwrap();
        let read =
            super::super::browser::observed_read(observed_form(&form.id, json!({})), Vec::new());
        let error = ReadError::from("read failed");
        for (visible, structured, read) in [
            (false, true, Ok(&read)),
            (false, false, Ok(&read)),
            (true, true, Ok(&read)),
            (false, true, Err(&error)),
        ] {
            let mut item = json!({
                "item": control.name, "text": "",
                "properties": {"ControlSource": "PartID", "DecimalPlaces": "255", "TabStop": "True"}
            });
            if structured {
                item["state"] = json!({"visible": visible, "enabled": true, "locked": false});
            } else {
                item["properties"]["Visible"] = truth(visible);
                item["properties"]["Enabled"] = json!("True");
                item["properties"]["Locked"] = json!("False");
            }
            let scenario: Scenario = serde_json::from_value(json!({
                "id": "example", "steps": [], "tables": [], "state": {}, "items": [item]
            }))
            .unwrap();
            let mut checks = Checks::default();
            checks.scenario(
                &input,
                "F1",
                Some(form),
                &scenario,
                read,
                &WindowSizes::new(),
            );
            let report = checks.finish().g4a;
            if !visible && read.is_ok() {
                assert_eq!(
                    serde_json::to_value(&report.counts).unwrap(),
                    json!({"pass": 1, "fail": 0, "notJudged": 5, "reasons": {"hiddenControl": 5}})
                );
                let check = report
                    .checks
                    .iter()
                    .find(|check| check.property.eq_ignore_ascii_case("visible"))
                    .unwrap();
                assert_eq!(check.outcome, GateOutcome::Pass);
                assert_eq!(
                    check.observed,
                    Some(if structured {
                        json!(false)
                    } else {
                        truth(false)
                    })
                );
            } else {
                assert_eq!(
                    (
                        report.counts.pass,
                        report.counts.fail,
                        report.counts.not_judged
                    ),
                    (0, 6, 0)
                );
            }
        }
    }

    fn order_test_row(id: &str, received: Option<[&str; 2]>) -> Vec<(&'static str, Value)> {
        let mut row = vec![("Id", json!({"kind": "number", "decimal": id, "scale": 0}))];
        if let Some(received) = received {
            row.push((
                "Received",
                json!({"kind": "dateTime", "value": received[usize::from(id == "2")]}),
            ));
        }
        row
    }

    fn check_terms(then_id: bool) -> Vec<rfm_ir::data_app::OrderTerm> {
        let mut order = vec![rfm_ir::data_app::OrderTerm {
            field: "Received".into(),
            descending: true,
        }];
        if then_id {
            order.push(rfm_ir::data_app::OrderTerm {
                field: "Id".into(),
                descending: false,
            });
        }
        order
    }

    type OrderCase = (Option<[&'static str; 2]>, bool, GateOutcome);

    fn order_cases() -> [OrderCase; 4] {
        let tie = Some(["2004-07-12T08:15:00"; 2]);
        let descending = Some(["2004-07-13T08:15:00", "2004-07-12T08:15:00"]);
        [
            (tie, false, GateOutcome::Pass),
            (descending, false, GateOutcome::Fail),
            (tie, true, GateOutcome::Fail),
            (None, false, GateOutcome::NotEvaluable),
        ]
    }

    fn assert_order_outcome(check: &FormCheck, expected: GateOutcome) {
        assert_eq!(check.outcome, expected);
        let reason = (expected == GateOutcome::NotEvaluable).then(|| json!("orderTermNotRecorded"));
        assert_eq!(check.not_judged.map(|reason| json!(reason)), reason);
    }

    fn child_row_checks(
        record_count: Option<&str>,
        positions: &[&str],
        received: Option<[&str; 2]>,
        configure_child: impl FnOnce(&mut FormModule),
    ) -> FormG4aReport {
        let mut input: DataAppInput = serde_json::from_str(include_str!(
            "../../../../access/tests/expected/forms_f1.json"
        ))
        .unwrap();
        let child = input
            .forms
            .iter_mut()
            .find(|form| form.id == "f-2")
            .unwrap();
        configure_child(child);
        let form = &input.forms[0];
        let control = form
            .controls
            .iter()
            .find(|control| matches!(control.kind, ControlKind::Subform { .. }))
            .unwrap();
        let columns: Vec<_> = order_test_row("1", received)
            .into_iter()
            .map(|(field, _)| field)
            .collect();
        let mut properties = json!({"Columns": json!(columns).to_string()});
        if let Some(count) = record_count {
            properties["RecordCount"] = json!(count);
        }
        let reference = ["1", "2"].map(|id| {
            order_test_row(id, received)
                .into_iter()
                .map(|(_, value)| value)
                .collect::<Vec<_>>()
        });
        let scenario: Scenario = serde_json::from_value(json!({
            "id": "example", "steps": [], "tables": [], "state": {},
            "items": [{"item": control.name, "text": "", "properties": properties,
                "rows": reference}]
        }))
        .unwrap();
        let rows: Vec<_> = positions
            .iter()
            .map(|id| {
                order_test_row(id, received)
                    .into_iter()
                    .map(|(field, value)| (field.to_owned(), value))
                    .collect::<serde_json::Map<_, _>>()
            })
            .collect();
        let target = observed_form(&form.id, json!({}));
        let child = observed_form(
            "f-2",
            json!({
                "hostControl": control.dom_id, "count": positions.len(),
                "records": {"first": 0, "rows": rows}
            }),
        );
        let read = super::super::browser::observed_read(target, vec![child]);
        let mut checks = Checks::default();
        checks.scenario(
            &input,
            "F1",
            Some(form),
            &scenario,
            Ok(&read),
            &WindowSizes::new(),
        );
        checks.finish().g4a
    }

    #[test]
    fn recorded_child_count_is_checked_even_when_the_recorded_cells_match() {
        for (count, failure) in [(Some("3"), 1), (None, 0), (Some("2"), 0)] {
            let report = child_row_checks(count, &["1", "2"], None, |_| {});
            assert_eq!(
                report.counts.fail, failure,
                "recorded child count {count:?}"
            );
            assert_eq!(report.counts.pass, 1 - failure);
        }
    }

    #[test]
    fn child_row_order_is_required_only_with_an_explicit_order() {
        for ordered in [true, false] {
            let report = child_row_checks(None, &["2", "1"], None, |child| {
                child.record_source.as_mut().unwrap().order = if ordered {
                    vec![rfm_ir::data_app::OrderTerm {
                        field: "Id".into(),
                        descending: false,
                    }]
                } else {
                    Vec::new()
                };
            });
            assert_eq!(
                report.counts.fail,
                usize::from(ordered),
                "child order stated: {ordered}"
            );
            assert_eq!(report.counts.pass, usize::from(!ordered));
            assert_eq!(report.findings.len(), usize::from(!ordered));
        }
    }

    #[test]
    fn ordered_child_rows_compare_only_stated_terms() {
        for (received, then_id, expected) in order_cases() {
            let report = child_row_checks(None, &["2", "1"], received, |child| {
                child.record_source.as_mut().unwrap().order = check_terms(then_id);
            });
            let check = report
                .checks
                .iter()
                .find(|check| check.property == "rows")
                .unwrap();
            assert_order_outcome(check, expected);
            assert!(
                report.findings.is_empty(),
                "order inside a tie is not a finding"
            );
        }
    }

    #[test]
    fn target_row_order_is_required_only_with_an_explicit_order() {
        for ordered in [true, false] {
            let mut input: DataAppInput = serde_json::from_str(include_str!(
                "../../../../access/tests/expected/forms_f1.json"
            ))
            .unwrap();
            let source = input.forms[0].record_source.as_mut().unwrap();
            source.order = if ordered {
                vec![rfm_ir::data_app::OrderTerm {
                    field: "Id".into(),
                    descending: false,
                }]
            } else {
                Vec::new()
            };
            input
                .entities
                .iter_mut()
                .find(|entity| entity.id == source.read)
                .unwrap()
                .key = vec!["Id".into()];
            let form = &input.forms[0];
            let number = |decimal: &str| json!({"kind": "number", "decimal": decimal, "scale": 0});
            let keys = json!([[{"field": "Id", "value": number("1")}], [{"field": "Id", "value": number("2")}]]);
            let scenario: Scenario = serde_json::from_value(json!({
                "id": "example", "steps": [], "tables": [], "items": [],
                "state": {"RecordKeys": keys.to_string()}
            }))
            .unwrap();
            let target = observed_form(
                &form.id,
                json!({
                    "count": 2, "records": {"first": 0, "rows": [{"Id": number("2")}, {"Id": number("1")}]}
                }),
            );
            let read = super::super::browser::observed_read(target, Vec::new());
            let mut checks = Checks::default();
            checks.scenario(
                &input,
                "F1",
                Some(form),
                &scenario,
                Ok(&read),
                &WindowSizes::new(),
            );
            let report = checks.finish().g4a;
            assert_eq!(
                report.counts.fail,
                usize::from(ordered),
                "target order stated: {ordered}"
            );
        }
    }

    #[test]
    fn ordered_target_rows_compare_only_stated_terms() {
        let mut input: DataAppInput = serde_json::from_str(include_str!(
            "../../../../access/tests/expected/forms_f1.json"
        ))
        .unwrap();
        let read_entity = input.forms[0].record_source.as_ref().unwrap().read.clone();
        input
            .entities
            .iter_mut()
            .find(|entity| entity.id == read_entity)
            .unwrap()
            .key = vec!["Id".into()];
        for ((received, then_id, expected), app_has_received) in order_cases()
            .into_iter()
            .flat_map(|case| [(case, true), (case, false)])
        {
            input.forms[0].record_source.as_mut().unwrap().order = check_terms(then_id);
            let form = &input.forms[0];
            let keys = ["1", "2"].map(|id| {
                order_test_row(id, received)
                    .into_iter()
                    .map(|(field, value)| json!({"field": field, "value": value}))
                    .collect::<Vec<_>>()
            });
            let scenario: Scenario = serde_json::from_value(json!({
                "id": "example", "steps": [], "tables": [], "items": [],
                "state": {"RecordKeys": json!(keys).to_string()}
            }))
            .unwrap();
            let rows = ["2", "1"].map(|id| {
                order_test_row(id, received.filter(|_| app_has_received))
                    .into_iter()
                    .map(|(field, value)| (field.to_owned(), value))
                    .collect::<serde_json::Map<_, _>>()
            });
            let target = observed_form(
                &form.id,
                json!({"count": 2, "records": {"first": 0, "rows": rows}}),
            );
            let read = super::super::browser::observed_read(target, Vec::new());
            let mut checks = Checks::default();
            checks.scenario(
                &input,
                "F1",
                Some(form),
                &scenario,
                Ok(&read),
                &WindowSizes::new(),
            );
            let report = checks.finish().g4a;
            let check = report
                .checks
                .iter()
                .find(|check| check.property == "rowOrder")
                .unwrap();
            assert_order_outcome(check, expected);
        }
    }

    #[test]
    fn sql_row_source_requires_the_rendered_list_to_name_the_exact_inventory_source() {
        let input: DataAppInput = serde_json::from_str(include_str!(
            "../../../../access/tests/expected/forms_f1.json"
        ))
        .unwrap();
        let form = super::super::browser::module(&input, "F1").unwrap();
        let control = form
            .controls
            .iter()
            .find(|control| control.name == "FindPart")
            .unwrap();
        let ControlKind::ComboBox { list, .. } = &control.kind else {
            panic!("expected a list");
        };
        let mut actual = observed_control(&control.dom_id, "comboBox");
        actual.list = Some(list.clone());
        actual.list_entity = Some("rowsource:F1.FindPart".into());
        let sql = "SELECT PartID, PartName FROM Parts ORDER BY PartName";
        assert!(row_source(&input, "F1", control, &actual, sql).1);
        assert!(row_source(&input, "F1", control, &actual, &format!("{sql} \t; \r\n")).1);
        assert!(!row_source(&input, "F2", control, &actual, sql).1);
        assert!(!row_source(&input, "F1", control, &actual, &format!("{sql};;")).1);
        actual.list_entity = Some("query:FindPart".into());
        assert!(!row_source(&input, "F1", control, &actual, sql).1);
    }

    #[test]
    fn named_and_value_row_sources_admit_only_their_written_forms() {
        let mut input: DataAppInput = serde_json::from_str(include_str!(
            "../../../../access/tests/expected/forms_f1.json"
        ))
        .unwrap();
        let control = input
            .forms
            .iter()
            .flat_map(|form| &form.controls)
            .find(|control| control.name == "ChooseStage")
            .unwrap()
            .clone();
        let ControlKind::ComboBox { list, .. } = &control.kind else {
            panic!("expected a list");
        };
        let mut actual = observed_control(&control.dom_id, "comboBox");
        actual.list = Some(list.clone());
        actual.list_entity = Some("query:qStageList".into());
        assert!(row_source(&input, "F3", &control, &actual, "[qstagelist]").1);
        for wrong in [
            " [[qStageList]]",
            " qStageList",
            "[[qStageList]]",
            "table:qStageList",
        ] {
            assert!(!row_source(&input, "F3", &control, &actual, wrong).1);
        }
        assert!(!named_source("Étapes", "étapes"));
        input
            .entities
            .iter_mut()
            .find(|entity| entity.id == "query:qStageList")
            .unwrap()
            .source = serde_json::from_value(json!("table:qStageList")).unwrap();
        assert!(!row_source(&input, "F3", &control, &actual, "qStageList").1);

        input
            .lists
            .iter_mut()
            .find(|candidate| &candidate.id == list)
            .unwrap()
            .source = ListSource::Values {
            values: vec!["Open".into(), "Ready".into()],
        };
        actual.list_entity = None;
        for exact in ["Open;Ready", r#""Open";"Ready""#] {
            assert!(row_source(&input, "F3", &control, &actual, exact).1);
        }
        for wrong in [r#""Open";Ready"#, "Open; Ready", "Open;Ready;"] {
            assert!(!row_source(&input, "F3", &control, &actual, wrong).1);
        }
        input
            .lists
            .iter_mut()
            .find(|candidate| &candidate.id == list)
            .unwrap()
            .source = ListSource::Values {
            values: vec!["Open;Ready".into(), r#""Closed""#.into()],
        };
        assert!(
            row_source(
                &input,
                "F3",
                &control,
                &actual,
                r#""Open;Ready";"""Closed""""#
            )
            .1
        );
        assert!(!row_source(&input, "F3", &control, &actual, r#"Open;Ready;"Closed""#).1);
    }

    fn option_outcomes(
        group_binding: Binding,
        group_field: Option<&str>,
        expected: &str,
    ) -> (GateOutcome, GateOutcome) {
        let mut input: DataAppInput = serde_json::from_str(include_str!(
            "../../../../access/tests/expected/forms_f5.json"
        ))
        .unwrap();
        let form = &mut input.forms[0];
        let group_index = form
            .controls
            .iter()
            .position(|control| matches!(control.kind, ControlKind::OptionGroup { .. }))
            .unwrap();
        let ControlKind::OptionGroup { binding, .. } = &mut form.controls[group_index].kind else {
            panic!("expected an option group");
        };
        *binding = group_binding;

        let form = &input.forms[0];
        let group = &form.controls[group_index];
        let member = form
            .controls
            .iter()
            .find(|control| {
                control.parent == Some(group.index)
                    && matches!(control.kind, ControlKind::OptionButton { .. })
            })
            .unwrap();
        let group_at = FormCheckAt {
            page: "F5".into(),
            scenario: "open".into(),
            item: Some(group.name.clone()),
            record: Some(1),
        };
        let member_at = FormCheckAt {
            item: Some(member.name.clone()),
            ..group_at.clone()
        };
        let item = ItemReference {
            item: group.name.clone(),
            record: group_at.record,
            rect: None,
            text: None,
            value: None,
            rows: None,
            state: None,
            properties: [("ControlSource".into(), expected.into())].into(),
            not_judged: None,
            access_error: None,
        };
        let mut actual_group = observed_control(&group.dom_id, "optionGroup");
        actual_group.field = group_field.map(str::to_owned);
        let mut checks = Checks::default();
        checks.control(
            &input,
            &group_at,
            &item,
            Some(group),
            Ok(Some(&actual_group)),
            None,
        );
        let group_outcome = checks.binding[0].outcome;
        checks
            .binding
            .push(equal(&group_at, "visible", json!(true), Some(json!(false))));
        let elsewhere = FormCheckAt {
            record: Some(2),
            ..group_at
        };
        checks.binding.push(equal(
            &elsewhere,
            "ControlSource",
            json!(expected),
            Some(json!(expected)),
        ));
        let actual_member = observed_control(&member.dom_id, "optionButton");
        let outcome = option_control_source(
            Some(form),
            &checks.binding,
            &member_at,
            member,
            Some(&actual_member),
            "",
        );
        (group_outcome, outcome.outcome)
    }

    #[test]
    fn admits_an_unbound_button_when_its_unbound_group_passes() {
        assert_eq!(
            option_outcomes(Binding::Unbound, None, ""),
            (GateOutcome::Pass, GateOutcome::Pass)
        );
    }

    #[test]
    fn admits_an_unbound_button_when_its_bound_group_passes() {
        assert_eq!(
            option_outcomes(
                Binding::Field {
                    name: "Choice".into()
                },
                Some("Choice"),
                "Choice"
            ),
            (GateOutcome::Pass, GateOutcome::Pass)
        );
    }

    #[test]
    fn does_not_admit_an_unbound_button_when_its_group_fails() {
        assert_eq!(
            option_outcomes(
                Binding::Field {
                    name: "Choice".into()
                },
                Some("Other"),
                "Choice"
            ),
            (GateOutcome::Fail, GateOutcome::Fail)
        );
    }

    fn number(decimal: &str, scale: u32) -> Vec<ExactValue> {
        vec![ExactValue::Number {
            decimal: decimal.into(),
            scale,
        }]
    }

    #[test]
    fn recognizes_reordering_without_losing_duplicate_rows_or_large_digits() {
        let a = number("9007199254740993", 0);
        let b = number("9007199254740992.0", 1);
        let expected = [a.clone(), a.clone(), b.clone()];
        assert_eq!(
            rows_match(&expected, &[b.clone(), a.clone(), a.clone()], cell_key),
            Some(false)
        );
        assert_eq!(rows_match(&expected, &[b.clone(), a, b], cell_key), None);
    }

    #[test]
    fn compares_only_closed_list_cell_equivalences() {
        let text = |value: &str| ExactValue::Text {
            value: value.into(),
        };
        let digits = "9007199254740993";
        let access = [vec![text(digits), text("")]];
        let mut app = number(digits, 0);
        app.push(ExactValue::Null);
        let app = [app];
        assert_eq!(list_rows_match(&access, &app, &[]), Some(true));
        assert_eq!(
            list_rows_match(&[vec![ExactValue::Null]], &[vec![text("")]], &[]),
            None
        );
        assert_eq!(
            list_rows_match(&[number(digits, 0)], &[vec![text(digits)]], &[]),
            None
        );
        assert_eq!(rows_match(&access, &app, cell_key), None);
        let mut different = number("9007199254740993.0", 1);
        different.push(ExactValue::Null);
        assert_eq!(list_rows_match(&access, &[different], &[]), None);
        assert_eq!(
            list_rows_match(&[access[0].clone(), access[0].clone()], &app, &[]),
            None
        );
        let exact = vec![text("Ready")];
        let expected = [access[0].clone(), exact.clone()];
        let reordered = [exact, app[0].clone()];
        assert_eq!(list_rows_match(&expected, &reordered, &[]), Some(false));
        assert_eq!(list_rows_match(&reordered, &expected, &[]), None);
        assert_eq!(
            rows_match(&[number("100", 2)], &[number("1", 0)], cell_key),
            None
        );
    }

    #[test]
    fn compares_currency_lexemes_exactly_and_only_against_a_number() {
        let text = |value: &str| ExactValue::Text {
            value: value.into(),
        };
        let expected = [vec![text("18")], vec![text("-2.5")]];
        let actual = [number("18.0000", 4), number("-2.5000", 4)];
        assert_eq!(list_rows_match(&expected, &actual, &[true]), Some(true));
        assert_eq!(list_rows_match(&expected, &actual, &[false]), None);
        assert_eq!(list_rows_match(&expected, &actual[..1], &[true]), None);
        assert_eq!(
            list_rows_match(&[number("18", 0)], &expected[..1], &[true]),
            None
        );
        assert_eq!(
            list_rows_match(&expected, &[actual[1].clone(), actual[0].clone()], &[true]),
            Some(false)
        );
        for invalid in ["1,234.50", "$1234.50", "1.2345e3", "+1234.50", "1234."] {
            assert_eq!(
                list_rows_match(&[vec![text(invalid)]], &[number("1234.5000", 4)], &[true]),
                None
            );
        }
        assert_eq!(
            list_rows_match(&expected[..1], &[vec![text("18.0000")]], &[true]),
            None
        );
        assert_eq!(
            list_rows_match(
                &[vec![text("922337203685477.5807")]],
                &[number("922337203685477.5806", 4)],
                &[true]
            ),
            None
        );
    }

    #[test]
    fn currency_pairs_do_not_consume_the_wrong_row_in_a_multiset() {
        let text = |value: &str| ExactValue::Text {
            value: value.into(),
        };
        let exact = |decimal: &str| ExactValue::Number {
            decimal: decimal.into(),
            scale: 4,
        };
        let expected = [vec![text("18"), text("19")], vec![text("18.0"), text("19")]];
        let either = vec![exact("18.0000"), text("19")];
        let first_only = vec![text("18"), exact("19.0000")];
        assert_eq!(
            list_rows_match(&expected, &[either, first_only], &[true, true]),
            Some(false)
        );
    }

    #[test]
    fn input_only_and_reference_value_slots_have_distinct_counts() {
        let mut input: DataAppInput = serde_json::from_str(include_str!(
            "../../../../access/tests/expected/forms_f1.json"
        ))
        .unwrap();
        let form = super::super::browser::module(&input, "F1").unwrap();
        let ref_name = form.controls[0].name.clone();
        let input_name = form.controls[1].name.clone();
        let mut slot = input.slots[0].clone();
        slot.form.clone_from(&form.id);
        slot.control = Some(input_name.clone());
        slot.event = "Value".into();
        input.slots = vec![slot];
        let form = super::super::browser::module(&input, "F1").unwrap();
        let scenario: Scenario = serde_json::from_value(json!({
            "id": "example", "steps": [], "tables": [], "state": {},
            "items": [
                {"item": ref_name, "notJudged": "valueSlot", "properties": {}},
                {"item": input_name, "text": "native value", "properties": {}}
            ]
        }))
        .unwrap();
        let target = observed_form(&form.id, json!({}));
        let read = super::super::browser::observed_read(target, Vec::new());
        let mut checks = Checks::default();
        checks.scenario(
            &input,
            "F1",
            Some(form),
            &scenario,
            Ok(&read),
            &WindowSizes::new(),
        );
        let counts = checks.finish().g2.counts;
        assert_eq!(counts.not_judged, 2);
        assert_eq!(
            serde_json::to_value(counts.reasons).unwrap(),
            json!({"valueSlot": 1, "inputValueSlot": 1}),
            "input-only and reference value slots must have separate reasons"
        );
    }

    #[test]
    fn rich_text_requires_the_exact_shown_text_and_fails_an_explicit_refusal() {
        let at = FormCheckAt {
            page: "Form".into(),
            scenario: "open".into(),
            item: Some("Notes".into()),
            record: Some(0),
        };
        let mut actual = observed_control("notes", "textBox");
        actual.text = Some("One\r\nTwo & <em>".into());
        for (reference, expected) in [
            ("One\r\nTwo & <em>", GateOutcome::Pass),
            ("One\nTwo & <em>", GateOutcome::Fail),
            ("<div>One<br>Two &amp; &lt;em&gt;</div>", GateOutcome::Fail),
        ] {
            assert_eq!(
                text_check(&at, Some(reference), Ok(Some(&actual)), None, false).outcome,
                expected
            );
        }
        actual.text = Some("Value unavailable".into());
        actual.value_status = Some(UNSUPPORTED_RICH_TEXT.into());
        let refused = text_check(
            &at,
            Some("Value unavailable"),
            Ok(Some(&actual)),
            Some(FormNotJudged::SourceReaderLimit),
            false,
        );
        assert_eq!(refused.outcome, GateOutcome::Fail);
        assert_eq!(refused.observed, Some(json!("unsupportedRichText")));
        assert_eq!(refused.not_judged, None);
    }

    #[test]
    fn rich_text_formatting_is_reported_once_per_bound_control() {
        let mut input: DataAppInput = serde_json::from_str(include_str!(
            "../../../../access/tests/expected/forms_f5.json"
        ))
        .unwrap();
        let form = &mut input.forms[0];
        let mut boxes = form.controls.iter_mut().filter_map(|control| {
            let ControlKind::TextBox {
                binding, display, ..
            } = &mut control.kind
            else {
                return None;
            };
            display.rich_text = true;
            Some((&control.name, binding))
        });
        let (name, binding) = boxes.next().unwrap();
        *binding = Binding::Field {
            name: "Notes".into(),
        };
        let (_, binding) = boxes.next().unwrap();
        *binding = Binding::Unbound;
        let name = name.clone();
        let scenario = Scenario {
            id: "first".into(),
            steps: Vec::new(),
            state: BTreeMap::new(),
            window: None,
            items: Vec::new(),
            tables: Vec::new(),
        };
        let mut checks = Checks::default();
        checks.rich_text_findings("Form", Some(form), &scenario);
        checks.rich_text_findings(
            "Form",
            Some(form),
            &Scenario {
                id: "second".into(),
                ..scenario
            },
        );
        let findings = checks.finish().g4a.findings;
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].at.item.as_ref(), Some(&name));
        assert_eq!(findings[0].reason, FormFindingKind::RichTextFormatting);
    }

    #[test]
    fn compares_far_edges_not_just_size_and_origin() {
        let expected = px(RefRect {
            unit: RectUnit::Twips,
            left: 30,
            top: 45,
            width: 90,
            height: 120,
        })
        .unwrap();
        let within = PixelRect {
            x: 2.5,
            width: 6.5,
            ..expected
        };
        let outside = PixelRect {
            x: 2.75,
            width: 6.75,
            ..expected
        };
        assert!(edge_error(expected, within) <= TOLERANCE_PX);
        assert!(edge_error(expected, outside) > TOLERANCE_PX);
    }

    #[test]
    fn checks_written_datasheet_sizes_without_using_rectangle_origins() {
        let at = FormCheckAt {
            page: "Form".into(),
            scenario: "open".into(),
            item: None,
            record: Some(0),
        };
        let mut checks = Checks::default();
        checks.length(&at, "rowHeight", 24.0, Some(25.0));
        checks.length(&at, "rowHeight", 24.0, Some(25.25));
        checks.length(&at, "rowHeight", 24.0, None);
        assert_eq!(
            checks
                .layout
                .iter()
                .map(|check| check.outcome)
                .collect::<Vec<_>>(),
            [GateOutcome::Pass, GateOutcome::Fail, GateOutcome::Fail]
        );
    }

    #[test]
    fn a_read_error_does_not_exempt_repeated_text_as_identity_unavailable() {
        let input: DataAppInput = serde_json::from_str(include_str!(
            "../../../../access/tests/expected/forms_f1.json"
        ))
        .unwrap();
        let form = super::super::browser::module(&input, "F1").unwrap();
        let reference = json!([[{
            "field": "Id", "value": {"kind": "number", "decimal": "1", "scale": 0}
        }]])
        .to_string();
        let scenario: Scenario = serde_json::from_value(json!({
            "id": "example", "steps": [], "tables": [], "state": {"RecordKeys": reference},
            "items": [{"item": form.controls[0].name, "record": 0, "text": "shown", "properties": {}}]
        }))
        .unwrap();
        let mut checks = Checks::default();
        checks.scenario(
            &input,
            "F1",
            Some(form),
            &scenario,
            Err(&ReadError::from("read failed")),
            &WindowSizes::new(),
        );
        let check = checks.finish().g2.checks.into_iter().next().unwrap();
        assert_eq!(
            check.outcome,
            GateOutcome::Fail,
            "a read error leaves no observed repeated text"
        );
        assert_eq!(check.not_judged, None);
        assert_eq!(check.observed, None);
    }

    #[test]
    fn incomplete_or_unknown_form_observations_fail_the_corresponding_checks() {
        let input: DataAppInput = serde_json::from_str(include_str!(
            "../../../../access/tests/expected/forms_f1.json"
        ))
        .unwrap();
        let form = super::super::browser::module(&input, "F1").unwrap();
        let text = form
            .controls
            .iter()
            .find(|control| binding(control).is_some())
            .unwrap();
        let read_error = ReadError::from("read failed");
        let mut scenario: Scenario = serde_json::from_value(json!({
            "id": "example", "steps": [], "tables": [],
            "state": { "AllowEdits": "notJudged: invented error" },
            "window": { "unit": "twips", "left": 0, "top": 0,
                        "width": i64::MAX, "height": 10 },
            "items": [{"item": text.name, "properties": {}}]
        }))
        .unwrap();
        let mut checks = Checks::default();
        checks.not_read("F1", &scenario, "invented error");
        checks.scenario(
            &input,
            "F1",
            Some(form),
            &scenario,
            Err(&read_error),
            &WindowSizes::new(),
        );
        let report = checks.finish();
        let failed = |checks: &[FormCheck], property| {
            checks
                .iter()
                .any(|check| check.property == property && check.outcome == GateOutcome::Fail)
        };
        assert!(failed(&report.g2.checks, "text"));
        assert!(
            report
                .g2
                .checks
                .iter()
                .any(|check| check.expected == Some(json!("shown text evidence"))
                    && check.outcome == GateOutcome::Fail)
        );
        assert!(failed(&report.g4a.checks, "AllowEdits"));
        assert!(failed(&report.g4a.checks, "form"));
        assert!(failed(&report.g4b.checks, "insideSize"));

        scenario.items[0].not_judged = Some("invented error".into());
        scenario.items[0].record = Some(0);
        let mut checks = Checks::default();
        checks.scenario(
            &input,
            "F1",
            Some(form),
            &scenario,
            Err(&read_error),
            &WindowSizes::new(),
        );
        let report = checks.finish();
        assert!(failed(&report.g2.checks, "recordKeys"));
        assert!(failed(&report.g2.checks, "text"));
        assert_eq!(report.g2.counts.not_judged, 0);
        scenario.state.insert("RecordKeys".into(), "{}".into());
        assert!(matches!(
            identity::positions(identity::declared_key(&input, Some(form)), &scenario, None),
            Err("malformedRecordKeys")
        ));
    }

    #[test]
    fn only_numbered_access_text_limits_are_not_judged() {
        let input: DataAppInput = serde_json::from_str(include_str!(
            "../../../../access/tests/expected/forms_f1.json"
        ))
        .unwrap();
        let item = |reason, access_error, value| {
            json!({
                "item": "Invented", "notJudged": reason, "accessError": access_error, "value": value,
                "state": {"visible": false, "enabled": true, "locked": false}, "properties": {}
            })
        };
        let old_focus = "Access can't move the focus to the control Invented.";
        let old_expression = "You entered an expression that has no value.";
        let value = json!({"kind": "text", "value": "invented"});
        let scenario: Scenario = serde_json::from_value(json!({
            "id": "example", "steps": [], "tables": [], "state": {},
            "items": [
                item("sourceReaderLimit", Some(2110), value.clone()),
                item("sourceReaderLimit", Some(2427), Value::Null),
                item("sourceReaderLimit", Some(9999), Value::Null),
                item("sourceReaderLimit", None, Value::Null),
                item(old_focus, None, value),
                item(old_expression, None, Value::Null),
                item("recordIdentityAmbiguous", None, Value::Null),
                item("recordIdentityUnpaired", None, Value::Null)
            ]
        }))
        .unwrap();
        let mut checks = Checks::default();
        checks.scenario(
            &input,
            "F1",
            None,
            &scenario,
            Err(&ReadError::from("read failed")),
            &WindowSizes::new(),
        );
        for check in &checks.text[..2] {
            assert_eq!(check.outcome, GateOutcome::NotEvaluable);
            assert_eq!(check.not_judged, Some(FormNotJudged::SourceReaderLimit));
        }
        assert_eq!(checks.text[2].outcome, GateOutcome::Fail);
        assert_eq!(
            checks.text[2].observed,
            Some(json!({"reason": "unrecognizedReason", "accessError": 9999}))
        );
        for check in &checks.text[3..] {
            assert_eq!(check.outcome, GateOutcome::Fail);
            assert_eq!(check.observed, Some(json!("unrecognizedReason")));
        }
    }

    #[test]
    fn access_2185_needs_an_empty_scenario_and_a_confirmed_expression() {
        let input: DataAppInput = serde_json::from_str(include_str!(
            "../../../../access/tests/expected/forms_f1.json"
        ))
        .unwrap();
        let mut form = super::super::browser::module(&input, "F1").unwrap().clone();
        let index = form
            .controls
            .iter()
            .position(|control| matches!(control.kind, ControlKind::TextBox { .. }))
            .unwrap();
        let expression = "=Sum([Amount])";
        let read_error = ReadError::from("read failed");
        for (count, source, is_expression, allowed) in [
            ("0", expression, true, true),
            ("1", expression, true, false),
            ("0", expression, false, false),
            ("0", "Amount", true, false),
        ] {
            let control = &mut form.controls[index];
            let ControlKind::TextBox { binding, .. } = &mut control.kind else {
                unreachable!()
            };
            *binding = if is_expression {
                Binding::Expression {
                    text: expression.into(),
                    expr: None,
                }
            } else {
                Binding::Field {
                    name: "Amount".into(),
                }
            };
            let scenario: Scenario = serde_json::from_value(json!({
                "id": "example", "steps": [], "tables": [], "state": {"RecordCount": count},
                "items": [{"item": control.name, "notJudged": "sourceReaderLimit",
                    "accessError": 2185, "properties": {"ControlSource": source}}]
            }))
            .unwrap();
            let mut checks = Checks::default();
            checks.scenario(
                &input,
                "F1",
                Some(&form),
                &scenario,
                Err(&read_error),
                &WindowSizes::new(),
            );
            if allowed {
                assert_eq!(checks.text[0].outcome, GateOutcome::NotEvaluable);
                assert_eq!(
                    checks.text[0].not_judged,
                    Some(FormNotJudged::SourceReaderLimit)
                );
                assert!(
                    checks
                        .binding
                        .iter()
                        .any(|check| check.property == "ControlSource"
                            && check.outcome == GateOutcome::Fail)
                );
            } else {
                let binding = checks
                    .binding
                    .iter()
                    .find(|check| check.property == "control")
                    .unwrap();
                for check in [&checks.text[0], binding] {
                    assert_eq!(check.outcome, GateOutcome::Fail);
                    assert_eq!(
                        check.observed,
                        Some(json!({"reason": "unrecognizedReason", "accessError": 2185}))
                    );
                }
            }
        }
    }

    #[test]
    fn hidden_and_unbound_items_need_text_or_a_closed_reason() {
        let input: DataAppInput = serde_json::from_str(include_str!(
            "../../../../access/tests/expected/forms_f1.json"
        ))
        .unwrap();
        let form = super::super::browser::module(&input, "F1").unwrap();
        let label = form
            .controls
            .iter()
            .find(|control| matches!(control.kind, ControlKind::Label { .. }))
            .unwrap();
        let textbox = form
            .controls
            .iter()
            .find(|control| matches!(control.kind, ControlKind::TextBox { .. }))
            .unwrap();
        let scenario: Scenario = serde_json::from_value(json!({
            "id": "example", "steps": [], "tables": [], "state": {},
            "items": [
                {"item": label.name, "properties": {}},
                {"item": textbox.name, "properties": {},
                 "state": {"visible": false, "enabled": true, "locked": false}}
            ]
        }))
        .unwrap();
        let mut checks = Checks::default();
        checks.scenario(
            &input,
            "F1",
            Some(form),
            &scenario,
            Err(&ReadError::from("read failed")),
            &WindowSizes::new(),
        );
        assert_eq!(checks.text.len(), 2);
        for check in checks.text {
            assert_eq!(check.outcome, GateOutcome::Fail);
            assert_eq!(check.expected, Some(json!("shown text evidence")));
        }
        let mut checks = Checks::default();
        checks.not_read("F1", &scenario, "engine entity unavailable");
        assert_eq!(checks.text.len(), 2);
        for check in checks.text {
            assert_eq!(check.outcome, GateOutcome::Fail);
            assert_eq!(check.expected, Some(json!("shown text evidence")));
        }
    }

    #[test]
    fn a_datasheet_cannot_omit_columns_sizes_or_ordering_evidence() {
        let mut scenario: Scenario = serde_json::from_value(json!({
            "id": "example", "steps": [], "state": {"CurrentView": "2"},
            "items": [], "tables": []
        }))
        .unwrap();
        let at = location("Form", &scenario, None);
        let mut checks = Checks::default();
        checks.datasheet(&at, &scenario, None, None);
        let failed = |checks: &[FormCheck], property| {
            checks
                .iter()
                .any(|check| check.property == property && check.outcome == GateOutcome::Fail)
        };
        assert!(failed(&checks.layout, "datasheetColumns"));
        assert!(failed(&checks.layout, "rowHeight"));

        scenario.state.insert(
            "DatasheetColumns".into(),
            r#"[{"name":"Amount","order":0}]"#.into(),
        );
        let mut checks = Checks::default();
        checks.datasheet(&at, &scenario, None, None);
        for property in ["datasheetColumns", "columnHidden", "columnWidth"] {
            assert!(failed(&checks.layout, property));
        }
    }
}
