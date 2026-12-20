//! The file `conformance.json`, as `migrate plan --out` and a run write it beside `plan.json`, and
//! the assembler's modules gate reads it (`packages/kit/src/dax/conformance.ts`,
//! `readConformance`): each module's states checked against the planner
//! ([`crate::template::conformance`]), the fused queries' ([`crate::template::fused_conformance`])
//! and the requests' as the app sends them ([`crate::requests::request_conformance`] over
//! [`crate::requests::app_requests`]), with the states left out and the forms a renderer must
//! reproduce.
//!
//! Written compact (format [`FORMAT`], one line) and without losing anything, because the cases
//! repeat a few states and texts many times ([`Compactor`]):
//!
//! - `values`: each distinct value of an input in a state written once, and so each distinct
//!   list of a case's `statements`, `members` and `renderedMembers`; a filter's list of more
//!   than `maxFilterValues` values or tuples as the generator `many` when it is exactly the
//!   generator's ([`fold_many`]);
//! - `bases`: each base state once, an index into `values` per input. A case's state is its
//!   `base` with the inputs in its own `state` replaced; the base is its module's first state;
//! - `lines` and `texts`: each line of a text once, and each text as its lines' indices; a
//!   case's `query` and `rendered` are indices into `texts`, `null` where there is none, and so
//!   is the `text` of each of a request case's `parts` and of their `members`
//!   ([`crate::requests::StatementPart`]).
//!
//! The kit's conformance artifact (`packages/kit/src/dax/__fixtures__/conformance.json`) holds
//! its states the same way (`values`, `bases`, and `base` and `state` in each case).

use std::collections::HashMap;

use rfm_ir::plan::{FilterPredicate, InputValue, Literal, ScalarType};
use serde::Serialize;
use serde_json::{Map, Value, json};

use crate::requests::RequestConformanceCase;
use crate::template::{self, Conformance, FusedConformanceCase, GroupExcess, State};

/// The format of the compact file; the reader refuses any other.
pub const FORMAT: u64 = 2;

/// The lists of cases in the file, and the fields that name a case's module.
const CASE_LISTS: [(&str, &[&str]); 3] = [
    ("cases", &["worksheet"]),
    ("fused", &["fused"]),
    ("requests", &["dashboard", "request"]),
];

/// The fields of a case written by index into `texts`.
const TEXT_FIELDS: [&str; 2] = ["query", "rendered"];

/// A request case's statements with their own texts, each `text` (and each member's) written by
/// index into `texts`.
const PARTS: &str = "parts";

/// The fields of a case written by index into `values`.
const SHARED_FIELDS: [&str; 3] = ["statements", "members", "renderedMembers"];

/// The file for a workbook's conformance, compact.
///
/// # Errors
///
/// When a case cannot be written as JSON.
pub fn artifact(
    conformance: Conformance,
    fused: (Vec<FusedConformanceCase>, &[GroupExcess]),
    requests: (Vec<RequestConformanceCase>, &[GroupExcess]),
) -> Result<Value, serde_json::Error> {
    let ((fused, fused_excess), (requests, request_excess)) = (fused, requests);
    let Conformance { cases, excess } = conformance;
    let [(_, case_unit), (_, fused_unit), (_, request_unit)] = CASE_LISTS;
    let mut compactor = Compactor::new(template::MAX_FILTER_VALUES);
    let cases = compactor.cases(cases, case_unit, |c| std::mem::take(&mut c.state))?;
    let fused = compactor.cases(fused, fused_unit, |c| std::mem::take(&mut c.state))?;
    let requests = compactor.cases(requests, request_unit, |c| std::mem::take(&mut c.state))?;
    let mut file = json!({
        "format": FORMAT,
        "literals": template::literal_forms(),
        "filterForms": template::filter_forms(),
        "maxFilterValues": template::MAX_FILTER_VALUES,
        "cases": cases,
        "excess": serde_json::to_value(&excess)?,
        "fused": fused,
        "requests": requests,
    });
    // The fused queries' and the requests' states past the bounds, when there are any.
    for (key, excess) in [
        ("fusedExcess", fused_excess),
        ("requestExcess", request_excess),
    ] {
        if !excess.is_empty() {
            file[key] = serde_json::to_value(excess)?;
        }
    }
    compactor.finish(&mut file);
    Ok(file)
}

/// The file as written: one line.
///
/// # Errors
///
/// When the file cannot be written as JSON.
pub fn text(file: &Value) -> Result<String, serde_json::Error> {
    let mut text = serde_json::to_string(file)?;
    text.push('\n');
    Ok(text)
}

/// One table of distinct entries, each by its index in order of first use.
struct Table<V> {
    index: HashMap<String, usize>,
    entries: Vec<V>,
}

impl<V> Table<V> {
    fn new() -> Self {
        Self {
            index: HashMap::new(),
            entries: Vec::new(),
        }
    }

    fn add(&mut self, key: String, entry: impl FnOnce() -> V) -> usize {
        let entries = &mut self.entries;
        *self.index.entry(key).or_insert_with(|| {
            entries.push(entry());
            entries.len() - 1
        })
    }
}

/// The tables of a compact file, filled case by case: `values`, `bases`, `lines` and `texts`.
pub struct Compactor {
    max_values: usize,
    generated: Generated,
    values: Table<Value>,
    bases: Table<Map<String, Value>>,
    lines: Table<String>,
    texts: Table<Vec<usize>>,
}

impl Compactor {
    /// Empty tables, folding a filter's list of more than `max_values` entries ([`fold_many`]).
    #[must_use]
    pub fn new(max_values: usize) -> Self {
        Self {
            max_values,
            generated: Generated::default(),
            values: Table::new(),
            bases: Table::new(),
            lines: Table::new(),
            texts: Table::new(),
        }
    }

    /// The index of `value` in `values`; a filter's list past the bound folded ([`fold_many`]).
    pub fn value(&mut self, value: Value) -> usize {
        let value = self.generated.fold(value, self.max_values);
        self.values.add(value.to_string(), || value)
    }

    /// The index of an input's value in a state in `values`, as [`Compactor::value`] of its
    /// JSON; a list past the bound that the generator reproduces is folded without being written
    /// out first.
    fn input(&mut self, value: &InputValue) -> Result<usize, serde_json::Error> {
        let max = self.max_values;
        let folded = match value {
            InputValue::Filter(FilterPredicate::In { values, ranges }) if values.len() > max => {
                self.generated.list(values).map(|many| {
                    let shell = FilterPredicate::In {
                        values: Vec::new(),
                        ranges: ranges.clone(),
                    };
                    (shell, "values", many)
                })
            }
            InputValue::Filter(FilterPredicate::NotIn { values, ranges }) if values.len() > max => {
                self.generated.list(values).map(|many| {
                    let shell = FilterPredicate::NotIn {
                        values: Vec::new(),
                        ranges: ranges.clone(),
                    };
                    (shell, "values", many)
                })
            }
            InputValue::Filter(FilterPredicate::Tuples {
                with,
                rows,
                exclude,
            }) if rows.len() > max => self.generated.rows(rows).map(|many| {
                let shell = FilterPredicate::Tuples {
                    with: with.clone(),
                    rows: Vec::new(),
                    exclude: *exclude,
                };
                (shell, "rows", many)
            }),
            _ => None,
        };
        let value = match folded {
            Some((shell, key, many)) => {
                let mut value = serde_json::to_value(InputValue::Filter(shell))?;
                value[key] = many;
                value
            }
            None => self
                .generated
                .fold(serde_json::to_value(value)?, self.max_values),
        };
        Ok(self.values.add(value.to_string(), || value))
    }

    /// The index of `text` in `texts`, its lines added to `lines`.
    pub fn text(&mut self, text: &str) -> usize {
        let lines = &mut self.lines;
        self.texts.add(text.to_owned(), || {
            text.split('\n')
                .map(|line| lines.add(line.to_owned(), || line.to_owned()))
                .collect()
        })
    }

    /// Writes `case`'s `state` as `base` (an index into `bases`) and `state` (the inputs whose
    /// value differs from the base's, each an index into `values`). `unit` is the base of the
    /// case's module: empty before its first case, which sets it; a case that names other inputs
    /// than its module's base is its own base.
    pub fn case(&mut self, case: &mut Map<String, Value>, unit: &mut Map<String, Value>) {
        let Some(Value::Object(state)) = case.remove("state") else {
            return;
        };
        let state: Map<String, Value> = state
            .into_iter()
            .map(|(input, value)| (input, json!(self.value(value))))
            .collect();
        self.place(case, unit, state);
    }

    /// [`Compactor::case`] of each of `cases`, a list of the file (`unit_fields` naming a case's
    /// module), and its texts and shared values written by index: the list as written. Each
    /// case's state (taken by `state_of`) is written from its values, not from its JSON, so that
    /// a list past the bound is never written out in full.
    fn cases<C: Serialize>(
        &mut self,
        cases: Vec<C>,
        unit_fields: &[&str],
        state_of: fn(&mut C) -> State,
    ) -> Result<Value, serde_json::Error> {
        let mut bases: HashMap<String, Map<String, Value>> = HashMap::new();
        let mut out = Vec::with_capacity(cases.len());
        for mut case in cases {
            let state = state_of(&mut case);
            let Value::Object(mut case) = serde_json::to_value(&case)? else {
                return Err(serde::ser::Error::custom(
                    "a case is not written as an object",
                ));
            };
            let unit = unit_fields
                .iter()
                .map(|f| case.get(*f).map(Value::to_string).unwrap_or_default())
                .collect::<Vec<_>>()
                .join("\u{1f}");
            case.remove("state");
            let mut indices = Map::new();
            for (input, value) in &state {
                indices.insert(input.clone(), json!(self.input(value)?));
            }
            self.place(&mut case, bases.entry(unit).or_default(), indices);
            for key in TEXT_FIELDS {
                if let Some(Value::String(text)) = case.get(key) {
                    let at = self.text(text);
                    case.insert(key.to_owned(), json!(at));
                }
            }
            if let Some(Value::Array(parts)) = case.get_mut(PARTS) {
                for part in parts {
                    self.part_texts(part);
                }
            }
            for key in SHARED_FIELDS {
                if let Some(value) = case.remove(key) {
                    let at = self.value(value);
                    case.insert(key.to_owned(), json!(at));
                }
            }
            out.push(Value::Object(case));
        }
        Ok(Value::Array(out))
    }

    /// A request case's part ([`crate::requests::StatementPart`]) with its `text` and each of its
    /// `members`' `text` written by index into `texts` (a member's `null` kept).
    fn part_texts(&mut self, part: &mut Value) {
        if let Some(Value::String(text)) = part.get("text") {
            let at = self.text(text);
            part["text"] = json!(at);
        }
        if let Some(Value::Array(members)) = part.get_mut("members") {
            for member in members {
                if let Some(Value::String(text)) = member.get("text") {
                    let at = self.text(text);
                    member["text"] = json!(at);
                }
            }
        }
    }

    /// Writes `state` (an index into `values` per input) on `case` as [`Compactor::case`] does.
    fn place(
        &mut self,
        case: &mut Map<String, Value>,
        unit: &mut Map<String, Value>,
        state: Map<String, Value>,
    ) {
        if unit.is_empty() {
            unit.clone_from(&state);
        }
        let same_inputs = unit.len() == state.len() && state.keys().all(|k| unit.contains_key(k));
        let (base, diff) = if same_inputs {
            let diff: Map<String, Value> = state
                .into_iter()
                .filter(|(k, v)| unit.get(k) != Some(v))
                .collect();
            (unit.clone(), diff)
        } else {
            (state, Map::new())
        };
        let at = self
            .bases
            .add(Value::Object(base.clone()).to_string(), || base);
        case.insert("base".to_owned(), json!(at));
        case.insert("state".to_owned(), Value::Object(diff));
    }

    /// Adds the tables to `file` with its `format`: `values` and `bases`, and `lines` and
    /// `texts` when a text was added.
    pub fn finish(self, file: &mut Value) {
        let Value::Object(file) = file else { return };
        file.insert("format".to_owned(), json!(FORMAT));
        file.insert("values".to_owned(), Value::Array(self.values.entries));
        file.insert(
            "bases".to_owned(),
            Value::Array(self.bases.entries.into_iter().map(Value::Object).collect()),
        );
        if !self.texts.entries.is_empty() {
            file.insert("lines".to_owned(), json!(self.lines.entries));
            file.insert("texts".to_owned(), json!(self.texts.entries));
        }
    }
}

/// A filter's state with its list of more than `max` entries (`values` of `in` and `notIn`,
/// `rows` of `tuples`) written as the generator that expands to it exactly:
/// `{"kind": "many", "count": n, "from": <literal>}`, from the first value's type's origin
/// ([`template::many_origin`]), value `i` being [`template::many_value`]; for tuples the first
/// column is generated and the others are `rest` at every row. Any other value, and a list the
/// generator does not reproduce, is kept as it is.
#[must_use]
pub fn fold_many(value: Value, max: usize) -> Value {
    Generated::default().fold(value, max)
}

/// Each type's generated values, as values and as JSON, from its origin, as many as a list has
/// needed: made once for every list a file folds.
#[derive(Default)]
struct Generated {
    literals: HashMap<ScalarType, Vec<Literal>>,
    values: HashMap<ScalarType, Vec<Value>>,
}

/// The type a generated list of `head`'s type starts from; none for a null or a boolean.
fn generated_type(head: &Literal) -> Option<ScalarType> {
    Some(match head {
        Literal::Integer { .. } => ScalarType::Integer,
        Literal::Real { .. } => ScalarType::Real,
        Literal::String { .. } => ScalarType::String,
        Literal::Date { .. } => ScalarType::Date,
        Literal::DateTime { .. } => ScalarType::DateTime,
        Literal::Null | Literal::Boolean { .. } => return None,
    })
}

/// The generator `many` of `count` values from `from`, with `rest` when it generates rows.
fn many_value_of(
    from: &Literal,
    count: usize,
    rest: Option<Value>,
) -> Result<Value, serde_json::Error> {
    let mut out = Map::new();
    out.insert("kind".to_owned(), json!("many"));
    out.insert("count".to_owned(), json!(count));
    out.insert("from".to_owned(), serde_json::to_value(from)?);
    if let Some(rest) = rest {
        out.insert("rest".to_owned(), rest);
    }
    Ok(Value::Object(out))
}

impl Generated {
    /// The origin of `head`'s type and the first `n` values generated from it.
    fn literals(&mut self, head: &Literal, n: usize) -> Option<(Literal, &[Literal])> {
        let t = generated_type(head)?;
        let from = template::many_origin(t)?;
        let generated = self.literals.entry(t).or_default();
        while generated.len() < n {
            let next = template::many_value(&from, generated.len())?;
            generated.push(next);
        }
        Some((from, generated.get(..n)?))
    }

    /// The generator for `values`, when it reproduces them exactly.
    fn list(&mut self, values: &[Literal]) -> Option<Value> {
        let (from, generated) = self.literals(values.first()?, values.len())?;
        (values == generated)
            .then(|| many_value_of(&from, values.len(), None).ok())
            .flatten()
    }

    /// The generator for `rows`, when it reproduces them exactly: the first column generated,
    /// the others the first row's at every row.
    fn rows(&mut self, rows: &[Vec<Literal>]) -> Option<Value> {
        let (head, rest) = rows.first()?.split_first()?;
        let (from, generated) = self.literals(head, rows.len())?;
        let same = rows
            .iter()
            .zip(generated)
            .all(|(row, g)| row.split_first() == Some((g, rest)));
        if !same {
            return None;
        }
        let rest = serde_json::to_value(rest).ok()?;
        many_value_of(&from, rows.len(), Some(rest)).ok()
    }

    /// [`fold_many`].
    fn fold(&mut self, mut value: Value, max: usize) -> Value {
        let Some(kind) = value.get("kind").and_then(Value::as_str) else {
            return value;
        };
        let key = match kind {
            "in" | "notIn" => "values",
            "tuples" => "rows",
            _ => return value,
        };
        let folded = match value.get(key) {
            Some(Value::Array(list)) if list.len() > max => self.many(list, key == "rows"),
            _ => None,
        };
        if let Some(folded) = folded {
            value[key] = folded;
        }
        value
    }

    /// The generator for `list` (of rows, when `rows`), when it reproduces it exactly.
    fn many(&mut self, list: &[Value], rows: bool) -> Option<Value> {
        let first = list.first()?;
        let (head, rest) = if rows {
            let row = first.as_array()?;
            (row.first()?, Some(&row[1..]))
        } else {
            (first, None)
        };
        let t = generated_type(&serde_json::from_value::<Literal>(head.clone()).ok()?)?;
        let from = template::many_origin(t)?;
        let generated = self.values.entry(t).or_default();
        while generated.len() < list.len() {
            let next = template::many_value(&from, generated.len())?;
            generated.push(serde_json::to_value(next).ok()?);
        }
        let same = list
            .iter()
            .zip(generated.iter())
            .all(|(entry, generated)| match rest {
                Some(rest) => entry.as_array().is_some_and(|row| {
                    row.first() == Some(generated) && row.get(1..) == Some(rest)
                }),
                None => entry == generated,
            });
        if !same {
            return None;
        }
        many_value_of(&from, list.len(), rest.map(|r| Value::Array(r.to_vec()))).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The file in full again, as the kit's reader expands it.
    fn expand(mut file: Value) -> Value {
        let mut take = |key: &str| file.as_object_mut().unwrap().remove(key).unwrap();
        assert_eq!(take("format"), json!(FORMAT));
        let (values, bases, lines, texts) =
            (take("values"), take("bases"), take("lines"), take("texts"));
        let index = |v: &Value| usize::try_from(v.as_u64().unwrap()).unwrap();
        let value = |at: &Value| unfold(values[index(at)].clone());
        let text = |at: &Value| -> Value {
            if at.is_null() {
                return Value::Null;
            }
            let lines: Vec<&str> = texts[index(at)]
                .as_array()
                .unwrap()
                .iter()
                .map(|l| lines[index(l)].as_str().unwrap())
                .collect();
            json!(lines.join("\n"))
        };
        for (list, _) in CASE_LISTS {
            let Some(Value::Array(cases)) = file.get_mut(list) else {
                continue;
            };
            for case in cases.iter_mut() {
                let case = case.as_object_mut().unwrap();
                let base = &bases[index(&case.remove("base").unwrap())];
                let diff = case.remove("state").unwrap();
                let state: Map<String, Value> = base
                    .as_object()
                    .unwrap()
                    .iter()
                    .map(|(k, at)| (k.clone(), value(diff.get(k).unwrap_or(at))))
                    .collect();
                case.insert("state".to_owned(), Value::Object(state));
                for key in TEXT_FIELDS {
                    if let Some(at) = case.get(key) {
                        let t = text(at);
                        case.insert(key.to_owned(), t);
                    }
                }
                if let Some(Value::Array(parts)) = case.get_mut(PARTS) {
                    for part in parts {
                        part["text"] = text(&part["text"]);
                        if let Some(Value::Array(members)) = part.get_mut("members") {
                            for member in members {
                                member["text"] = text(&member["text"]);
                            }
                        }
                    }
                }
                for key in SHARED_FIELDS {
                    if let Some(at) = case.get(key) {
                        let v = value(at);
                        case.insert(key.to_owned(), v);
                    }
                }
            }
        }
        file
    }

    /// A value with its `many` expanded.
    fn unfold(mut value: Value) -> Value {
        for key in ["values", "rows"] {
            let Some(many) = value
                .get(key)
                .filter(|m| m.get("kind") == Some(&json!("many")))
            else {
                continue;
            };
            let from: Literal = serde_json::from_value(many["from"].clone()).unwrap();
            let count = usize::try_from(many["count"].as_u64().unwrap()).unwrap();
            let rest = many.get("rest").cloned();
            let list: Vec<Value> = (0..count)
                .map(|i| {
                    let v = serde_json::to_value(template::many_value(&from, i).unwrap()).unwrap();
                    match &rest {
                        Some(Value::Array(rest)) => {
                            let mut row = vec![v];
                            row.extend(rest.iter().cloned());
                            Value::Array(row)
                        }
                        _ => v,
                    }
                })
                .collect();
            value[key] = Value::Array(list);
        }
        value
    }

    fn generated(t: ScalarType, n: usize) -> Vec<Value> {
        let from = template::many_origin(t).unwrap();
        (0..n)
            .map(|i| serde_json::to_value(template::many_value(&from, i).unwrap()).unwrap())
            .collect()
    }

    #[test]
    fn the_compact_file_expands_to_the_full_one() {
        let int = |value: u64| json!({"kind": "integer", "value": value});
        let x = json!({"kind": "string", "value": "x"});
        let members = json!([{"worksheet": "ws:a", "columns": []}]);
        let full = json!({
            "maxFilterValues": 1000,
            "cases": [
                {"worksheet": "ws:a", "label": "saved", "state": {"p": int(1), "q": x},
                 "query": "EVALUATE\n  T\n", "rendered": "EVALUATE\n  T\n"},
                {"worksheet": "ws:a", "label": "p", "state": {"p": int(2), "q": x},
                 "query": null, "blocked": ["parameter"], "rendered": null,
                 "unserved": ["parameter"]},
                {"worksheet": "ws:b", "label": "saved", "state": {"q": x},
                 "query": "EVALUATE\n  T\n", "rendered": "EVALUATE\n  U"},
                {"worksheet": "ws:b", "label": "odd", "state": {"r": int(9_007_199_254_740_993)},
                 "query": "", "rendered": ""},
            ],
            "excess": [],
            "fused": [
                {"fused": "fused-1", "label": "saved", "state": {}, "query": null,
                 "members": members, "rendered": null, "renderedMembers": members},
            ],
            "requests": [
                {"dashboard": "db:d", "request": "request-1", "label": "saved",
                 "state": {"p": int(2)}, "statements": [{"kind": "worksheet", "worksheet": "ws:a"}],
                 "query": "EVALUATE\n  T\n", "rendered": "EVALUATE\n  T\n",
                 "parts": [
                     {"text": "EVALUATE\n  T\n"},
                     {"text": "EVALUATE\n  V\n", "members": [
                         {"worksheet": "ws:a", "text": "EVALUATE\n  T\n"},
                         {"worksheet": "ws:b", "text": null},
                     ]},
                 ]},
            ],
        });
        let mut compactor = Compactor::new(1000);
        let mut file = full.clone();
        for (list, unit_fields) in CASE_LISTS {
            let mut bases: HashMap<String, Map<String, Value>> = HashMap::new();
            for case in file[list].as_array_mut().unwrap() {
                let case = case.as_object_mut().unwrap();
                let unit = unit_fields
                    .iter()
                    .map(|f| case[*f].to_string())
                    .collect::<String>();
                compactor.case(case, bases.entry(unit).or_default());
                for key in TEXT_FIELDS {
                    if let Some(Value::String(t)) = case.get(key) {
                        let at = compactor.text(t);
                        case.insert(key.to_owned(), json!(at));
                    }
                }
                if let Some(Value::Array(parts)) = case.get_mut(PARTS) {
                    for part in parts {
                        compactor.part_texts(part);
                    }
                }
                for key in SHARED_FIELDS {
                    if let Some(v) = case.remove(key) {
                        let at = compactor.value(v);
                        case.insert(key.to_owned(), json!(at));
                    }
                }
            }
        }
        compactor.finish(&mut file);
        // The parts' texts among them: a text written once however many fields hold it.
        assert_eq!(file["texts"].as_array().unwrap().len(), 4, "{file:#}");
        assert_eq!(
            file["requests"][0]["parts"][1]["members"][1]["text"],
            Value::Null
        );
        // The members and the statements, each written once, beside the four values of inputs.
        assert_eq!(file["values"].as_array().unwrap().len(), 6, "{file:#}");
        // The second case differs from its module's first in one input.
        assert_eq!(file["cases"][1]["state"], json!({"p": 2}));
        assert_eq!(file["cases"][1]["base"], json!(0));
        // A case naming other inputs than its module's first is its own base.
        assert_eq!(file["cases"][3]["state"], json!({}));
        assert_ne!(file["cases"][3]["base"], file["cases"][2]["base"]);
        assert_eq!(
            file["fused"][0]["members"],
            file["fused"][0]["renderedMembers"]
        );
        assert_eq!(expand(file), full);
    }

    #[test]
    fn a_list_past_the_bound_is_written_as_its_generator() {
        for t in [
            ScalarType::Integer,
            ScalarType::Real,
            ScalarType::String,
            ScalarType::Date,
            ScalarType::DateTime,
        ] {
            let list = generated(t, 11);
            let state = json!({"kind": "in", "values": list});
            let folded = fold_many(state.clone(), 10);
            assert_eq!(folded["values"]["kind"], json!("many"), "{t:?}");
            assert_eq!(folded["values"]["count"], json!(11), "{t:?}");
            assert_eq!(unfold(folded), state, "{t:?}");
            // At the bound, it is kept as it is.
            assert_eq!(fold_many(state.clone(), 11), state, "{t:?}");
        }
        let generated_strings = generated(ScalarType::String, 3);
        assert_eq!(
            generated_strings[2],
            json!({"kind": "string", "value": "v00002"})
        );
        let days = generated(ScalarType::DateTime, 2);
        assert_eq!(
            days[1],
            json!({"kind": "dateTime", "value": "2000-01-02T00:00:00"})
        );
        assert_eq!(
            generated(ScalarType::Real, 2)[1],
            json!({"kind": "real", "value": "1.5"})
        );
    }

    #[test]
    fn tuples_past_the_bound_generate_their_first_column() {
        let rest = vec![
            json!({"kind": "string", "value": "a"}),
            json!({"kind": "integer", "value": 7}),
        ];
        let rows: Vec<Value> = generated(ScalarType::Date, 5)
            .into_iter()
            .map(|v| {
                let mut row = vec![v];
                row.extend(rest.iter().cloned());
                Value::Array(row)
            })
            .collect();
        let state = json!({"kind": "tuples", "rows": rows});
        let folded = fold_many(state.clone(), 4);
        assert_eq!(folded["rows"]["rest"], json!(rest));
        assert_eq!(unfold(folded), state);
        // A row whose other columns differ: kept literal.
        let mut odd = state.clone();
        odd["rows"][3][1] = json!({"kind": "string", "value": "b"});
        assert_eq!(fold_many(odd.clone(), 4), odd);
    }

    #[test]
    fn a_list_the_generator_does_not_reproduce_is_kept() {
        let mut list = generated(ScalarType::Integer, 6);
        list.swap(2, 3);
        let state = json!({"kind": "notIn", "values": list});
        assert_eq!(fold_many(state.clone(), 4), state);
        let from_one: Vec<Value> = (1..7)
            .map(|v| json!({"kind": "integer", "value": v}))
            .collect();
        let state = json!({"kind": "in", "values": from_one});
        assert_eq!(fold_many(state.clone(), 4), state);
        let range = json!({"kind": "range", "min": {"kind": "integer", "value": 0}});
        assert_eq!(fold_many(range.clone(), 0), range);
    }

    #[test]
    fn a_state_is_folded_from_its_values_as_from_its_json() {
        let rest = json!([{"kind": "string", "value": "a"}]);
        let rows = |list: Vec<Value>| -> Vec<Value> {
            list.into_iter()
                .map(|v| json!([v, rest[0].clone()]))
                .collect()
        };
        let mut swapped = generated(ScalarType::Integer, 6);
        swapped.swap(1, 2);
        let states = [
            json!({"kind": "in", "values": generated(ScalarType::String, 6)}),
            json!({"kind": "notIn", "values": generated(ScalarType::Date, 6)}),
            json!({"kind": "in", "values": swapped}),
            json!({"kind": "in", "values": generated(ScalarType::Real, 4)}),
            json!({"kind": "tuples", "rows": rows(generated(ScalarType::Integer, 6))}),
            json!({"kind": "range", "min": {"kind": "integer", "value": 0}}),
            // A run beside the list, and an excluded set of tuples, are kept when folded.
            json!({"kind": "notIn", "values": generated(ScalarType::String, 6),
                   "ranges": [{"min": {"kind": "string", "value": "x"},
                               "max": {"kind": "string", "value": "y"}}]}),
            json!({"kind": "tuples", "rows": rows(generated(ScalarType::Integer, 6)),
                   "exclude": true}),
        ];
        for state in states {
            let typed: InputValue = serde_json::from_value(state.clone()).unwrap();
            let (mut a, mut b) = (Compactor::new(4), Compactor::new(4));
            assert_eq!(a.input(&typed).unwrap(), 0);
            b.value(state.clone());
            assert_eq!(a.values.entries, b.values.entries, "{state}");
        }
    }

    #[test]
    fn a_generated_string_list_stops_at_five_digits() {
        let from = template::many_origin(ScalarType::String).unwrap();
        assert!(template::many_value(&from, template::MAX_MANY_STRINGS - 1).is_some());
        assert!(template::many_value(&from, template::MAX_MANY_STRINGS).is_none());
    }
}
